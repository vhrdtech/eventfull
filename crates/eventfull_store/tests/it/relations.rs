//! Relation values (CORE-53): one value per relation an item carries, kept through the window, the live log, a seal,
//! a crash and the backfill run, and lookups by value that equal a plain scan of every item pushed, late ones too.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use eventfull_core::{EventsDef, ItemRef, RunId, TrackId};
use eventfull_store::{
    ChunkCache, CloseAs, EventItem, ItemName, ItemRule, LiveClock, LiveLog, Neighbour, OpenFiles, Placed, ReadMode, Refused, Related,
    Relations, RunFollower, RunOptions, RunReader, RunSnapshot, RunWriter, Scanned, Store, StoreError, StoreOptions, StoreRoots,
    TrackSnapshot,
};
use eventfull_time::Tick;
use proptest::prelude::*;
use ww_tape::{RelationDefOwned, RelationIndex, RelationTarget, RelationValues, TrackDefOwned};

use crate::common;
use crate::live::{cache, options};

/// The relation `parent`: stored, never decreasing, the range index.
const PARENT: u16 = 0;
/// A context relation: no values.
const CONTEXT: u16 = 1;
/// The relation `key`: stored, any values.
const KEY: u16 = 2;

/// Track 1, instants, with `parent` (monotone, range), a `context` without values and `key` (any values).
fn related_def() -> TrackDefOwned {
    let mut def = common::track(1, 1, "child", "a", EventsDef::INSTANTS);
    let target = Some(RelationTarget { run: [7; 16], track: ww_tape::TrackId::new(99) });
    def.relations = vec![
        RelationDefOwned {
            name: "parent".into(),
            target,
            values: RelationValues::Stored,
            monotone: true,
            index: RelationIndex::Range,
        },
        RelationDefOwned {
            name: "context".into(),
            target,
            values: RelationValues::None,
            monotone: false,
            index: RelationIndex::None,
        },
        RelationDefOwned {
            name: "key".into(),
            target: None,
            values: RelationValues::Stored,
            monotone: false,
            index: RelationIndex::None,
        },
    ];
    def
}

fn related_id() -> TrackId {
    eventfull_store::describe::track_def_id(&related_def())
}

/// A writer of run `seed` with the related track and its handle.
fn related_writer(root: &std::path::Path, seed: u64, o: RunOptions) -> (common::W, eventfull_store::EventsWriter) {
    let mut w = common::W::create(root, &common::run_record(seed), o).expect("create");
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    let h = w.add_events_track(&related_def()).map(|()| w.events.remove(&1).expect("added")).expect("track");
    (w, h)
}

/// What `r` was refused with.
fn refused<T: std::fmt::Debug>(r: Result<T, StoreError>) -> Refused {
    match r {
        Err(StoreError::Refused(why)) => why,
        other => panic!("not refused: {other:?}"),
    }
}

/// One item pushed: its start, its values (parent, key) and its payload, which names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Pushed {
    start: i64,
    parent: u64,
    key: u64,
    id: u32,
}

/// The parent value of an item starting at `start`: never decreasing with the start, so with the item order.
fn parent_of(start: i64) -> u64 {
    u64::try_from(start / 7).expect("starts are not negative")
}

/// The ordinal an item name gives in the view that named it.
fn ord(name: &ItemName) -> u64 {
    match name {
        ItemName::Sealed(r) => r.ordinal,
        ItemName::Provisional(p) => p.seen_ordinal(),
    }
}

/// The payload id of item `o` of `items`.
fn id_of(items: &[EventItem], o: u64) -> u32 {
    let i = items.iter().find(|i| i.ordinal == o).unwrap_or_else(|| panic!("no item {o}"));
    u32::from_le_bytes(i.payload[..4].try_into().expect("4 bytes"))
}

/// Ids of the items a lookup found, read through the items of the run's track and its backfill copy.
fn ids(found: &Related, run: &[EventItem], late: &[EventItem]) -> Vec<u32> {
    let mut out: Vec<u32> = found
        .items
        .iter()
        .map(|n| id_of(run, ord(n)))
        .chain(found.late.iter().map(|n| id_of(late, ord(n))))
        .collect();
    out.sort_unstable();
    out
}

/// Every exact name lookups gave, with the id of the item it named: it must name that item in every later view.
type Exact = BTreeMap<ItemRef, u32>;

/// Keep the exact names of `found`, and check every name kept against the items of this view: `run` of run `run_id`,
/// `late` of its backfill run.
fn check_exact(exact: &mut Exact, found: &Related, (run_id, run): (RunId, &[EventItem]), late: &[EventItem]) -> Result<(), TestCaseError> {
    for (names, items) in [(&found.items, run), (&found.late, late)] {
        for r in names.iter().filter_map(ItemName::sealed) {
            let id = id_of(items, r.ordinal);
            prop_assert_eq!(*exact.entry(r).or_insert(id), id, "an exact name gave two items");
        }
    }
    for (r, id) in exact.iter() {
        let items = if r.run == run_id { run } else { late };
        prop_assert_eq!(id_of(items, r.ordinal), *id, "an exact name named another item later");
    }
    Ok(())
}

/// What a plain scan of every item pushed finds: ids whose value of `relation` lies in `lo..=hi`.
fn naive(model: &[Pushed], relation: u16, lo: u64, hi: u64) -> Vec<u32> {
    let mut out: Vec<u32> = model
        .iter()
        .filter(|p| (lo..=hi).contains(if relation == PARENT { &p.parent } else { &p.key }))
        .map(|p| p.id)
        .collect();
    out.sort_unstable();
    out
}

/// Items in sealed chunks of the related track in the part of `snap` that holds `name`.
fn sealed_items(snap: &RunSnapshot, name: &ItemName) -> u64 {
    let part = if name.run() == snap.run {
        Some(snap)
    } else {
        snap.backfill.as_deref()
    };
    part.and_then(|p| p.tracks.get(&related_id())).map_or(0, |t| t.sealed.items())
}

/// Every item of a track snapshot, read through `cache`.
fn all_items(t: Option<&TrackSnapshot>, cache: &ChunkCache) -> Vec<EventItem> {
    t.map(|t| t.items(None, cache).expect("items").items).unwrap_or_default()
}

/// Check the lookups of snapshot `snap` against `model` at spans `asks`, and every item's values.
fn check_snapshot(
    snap: &RunSnapshot,
    model: &[Pushed],
    asks: &[(u64, u64)],
    cache: &ChunkCache,
    exact: &mut Exact,
) -> Result<(), TestCaseError> {
    let rel = Relations::of_snapshot(snap, &related_def(), cache).expect("relations");
    let run = all_items(snap.tracks.get(&related_id()), cache);
    let late = all_items(snap.backfill.as_ref().and_then(|b| b.tracks.get(&related_id())), cache);
    prop_assert_eq!(run.len() + late.len(), model.len(), "every item is in the run or late");
    for (lo, span) in asks {
        let hi = lo + span;
        let found = rel.find(PARENT, *lo, hi).expect("find parent");
        prop_assert_eq!(found.late_scanned.is_some(), snap.backfill.is_some(), "the result says when it scanned late items");
        prop_assert!(!found.break_in_span, "no break was accepted");
        prop_assert!(found.items.windows(2).all(|w| ord(&w[0]) < ord(&w[1])), "ordinals ascending");
        prop_assert_eq!(ids(&found, &run, &late), naive(model, PARENT, *lo, hi), "parent in {}..={}", lo, hi);
        check_exact(exact, &found, (snap.run, &run), &late)?;
        let found = rel.find(KEY, *lo % 8, *lo % 8 + span % 3).expect("find key");
        prop_assert_eq!(ids(&found, &run, &late), naive(model, KEY, *lo % 8, *lo % 8 + span % 3), "key");
        let children = rel.children(*lo).expect("children");
        prop_assert_eq!(ids(&children, &run, &late), naive(model, PARENT, *lo, *lo));
    }
    let by_id: BTreeMap<u32, Pushed> = model.iter().map(|p| (p.id, *p)).collect();
    for (items, place) in [(&run, Placed::Run as fn(u64) -> Placed), (&late, Placed::Late)] {
        for i in items {
            let p = by_id[&u32::from_le_bytes(i.payload[..4].try_into().expect("4 bytes"))];
            let name = rel.name(place(i.ordinal)).expect("held");
            prop_assert_eq!(name.is_provisional(), i.ordinal >= sealed_items(snap, &name), "open items are provisional");
            prop_assert_eq!(rel.parent_item(&name).expect("parent"), Some(p.parent));
            prop_assert_eq!(rel.value(&name, KEY).expect("key"), Some(p.key));
        }
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 96, ..ProptestConfig::default() })]

    /// Pushes out of order within the window, late ones, seals and snapshots at random points: every lookup by value
    /// equals a scan of every item pushed, in the run and late, live and after the finish.
    #[test]
    fn lookups_equal_a_scan_of_every_item_pushed(
        chunk in 1u32..9,
        window in 0u32..6,
        steps in prop::collection::vec((0i64..40, 0u64..8, 0u8..12, 0u64..60), 1..160),
        asks in prop::collection::vec((0u64..60, 0u64..6), 1..6),
    ) {
        let root = tempfile::tempdir().expect("scratch");
        let cache = cache();
        let (w, mut h) = related_writer(root.path(), 31, options(chunk, window));
        let live = w.live();
        let mut model = Vec::new();
        let mut exact = Exact::new();
        let mut in_run = 0u32;
        for (i, (jitter, key, op, free)) in steps.iter().enumerate() {
            // past W + 1 items in the run one is final, at a start of 0 or more: a negative start is late, and its
            // parent any value, as the backfill run keeps no order of values
            let late = *op == 2 && in_run > window + 1;
            let p = if late { Pushed { start: -1 - jitter, parent: *free, key: *key, id: i as u32 } } else {
                let start = ((i as u64).cast_signed() * 4 - jitter).max(0);
                Pushed { start, parent: parent_of(start), key: *key, id: i as u32 }
            };
            h.push_related(Tick(p.start), Tick(p.start), 0, &p.id.to_le_bytes(), &[p.parent, p.key]).expect("push");
            in_run += u32::from(!late);
            model.push(p);
            match op {
                0 => h.seal().expect("seal"),
                1 => check_snapshot(&live.snapshot(), &model, &asks, &cache, &mut exact)?,
                _ => {}
            }
        }
        check_snapshot(&live.snapshot(), &model, &asks, &cache, &mut exact)?;
        drop(h);
        let done = w.close(CloseAs::Closed).expect("close");
        let main = RunReader::open(done.dir.as_ref().expect("a folder"), ReadMode::Prefix).expect("open");
        let back = done.backfill.as_ref().map(|b| RunReader::open(b.dir.as_ref().expect("a folder"), ReadMode::Prefix).expect("open backfill"));
        let rel = Relations::of_chain(&main.events, back.as_ref().map(|b| &b.events), related_id()).expect("relations");
        let run = main.events.items(related_id(), None).expect("items").items;
        let late = back.as_ref().map(|b| b.events.items(related_id(), None).expect("items").items).unwrap_or_default();
        prop_assert_eq!(run.len() + late.len(), model.len());
        for (lo, span) in &asks {
            let found = rel.find(PARENT, *lo, lo + span).expect("find");
            prop_assert_eq!(found.late_scanned.is_some(), back.is_some());
            prop_assert_eq!(ids(&found, &run, &late), naive(&model, PARENT, *lo, lo + span), "finished, parent");
            prop_assert!(found.items.iter().chain(&found.late).all(|n| !n.is_provisional()), "a finished run's items are sealed");
            check_exact(&mut exact, &found, (done.id, &run), &late)?;
            let found = rel.find(KEY, *lo % 8, *lo % 8).expect("find");
            prop_assert_eq!(ids(&found, &run, &late), naive(&model, KEY, *lo % 8, *lo % 8), "finished, key");
        }
    }
}

/// Late items whose parent values decrease, sealed into one backfill chunk: every lookup reads them back.
#[test]
fn late_values_that_decrease_read_back() {
    let root = tempfile::tempdir().expect("scratch");
    let cache = cache();
    let (w, mut h) = related_writer(root.path(), 36, options(4, 0));
    h.push_related(Tick(1000), Tick(1000), 0, &0u32.to_le_bytes(), &[100, 0]).expect("push");
    let mut model = vec![Pushed { start: 1000, parent: 100, key: 0, id: 0 }];
    for (i, parent) in [40u64, 5, 30, 1, 45].into_iter().enumerate() {
        let p = Pushed {
            start: (i as u64).cast_signed(),
            parent,
            key: i as u64,
            id: i as u32 + 1,
        };
        h.push_related(Tick(p.start), Tick(p.start), 0, &p.id.to_le_bytes(), &[p.parent, p.key])
            .expect("late");
        model.push(p);
    }
    h.seal().expect("seal");
    let asks = [(0, 100), (5, 0), (30, 15), (41, 3)];
    check_snapshot(&w.live().snapshot(), &model, &asks, &cache, &mut Exact::new()).expect("live");
    drop(h);
    let done = w.close(CloseAs::Closed).expect("close");
    let main = RunReader::open(done.dir.as_ref().expect("a folder"), ReadMode::Prefix).expect("open");
    let back = RunReader::open(done.backfill.as_ref().expect("late items").dir.as_ref().expect("a folder"), ReadMode::Prefix)
        .expect("open backfill");
    let rel = Relations::of_chain(&main.events, Some(&back.events), related_id()).expect("relations");
    let run = main.events.items(related_id(), None).expect("items").items;
    let late = back.events.items(related_id(), None).expect("items").items;
    for (lo, span) in asks {
        let found = rel.find(PARENT, lo, lo + span).expect("find");
        assert_eq!(ids(&found, &run, &late), naive(&model, PARENT, lo, lo + span), "parent in {lo}..={}", lo + span);
    }
    for i in &late {
        let name = rel.name(Placed::Late(i.ordinal)).expect("held");
        assert!(rel.value(&name, PARENT).expect("value").is_some());
    }
}

#[test]
fn a_track_with_relation_values_refuses_a_push_without_them() {
    let root = tempfile::tempdir().expect("scratch");
    let (w, mut h) = related_writer(root.path(), 32, options(8, 2));
    let want = |given| Refused::BadItem { track: 1, why: ItemRule::RelationValues { want: 2, given } };
    assert_eq!(refused(h.push(Tick(1), Tick(1), 0, b"x")), want(0));
    assert_eq!(refused(h.push_related(Tick(1), Tick(1), 0, b"x", &[1])), want(1));
    assert_eq!(refused(h.push_related(Tick(1), Tick(1), 0, b"x", &[1, 2, 3])), want(3));
    h.push_related(Tick(1), Tick(1), 0, b"x", &[1, 2]).expect("one per stored relation");
    drop(h);
    w.close(CloseAs::Closed).expect("close");
}

#[test]
fn a_decrease_is_refused_against_both_neighbours_and_the_newest_sealed_item() {
    let root = tempfile::tempdir().expect("scratch");
    let (w, mut h) = related_writer(root.path(), 33, options(2, 4));
    let decrease = |item, value, side, neighbour| Refused::BadItem {
        track: 1,
        why: ItemRule::RelationDecrease { relation: PARENT, item, value, side, neighbour },
    };
    for (s, v) in [(10, 5), (20, 6), (30, 8)] {
        h.push_related(Tick(s), Tick(s), 0, b"x", &[v, 0]).expect("push");
    }
    assert_eq!(
        refused(h.push_related(Tick(25), Tick(25), 0, b"x", &[5, 0])),
        decrease(2, 5, Neighbour::Before, 6),
        "below the item before its place"
    );
    assert_eq!(
        refused(h.push_related(Tick(25), Tick(25), 0, b"x", &[9, 0])),
        decrease(2, 9, Neighbour::After, 8),
        "above the item after it"
    );
    h.push_related(Tick(25), Tick(25), 0, b"x", &[7, 1]).expect("between them");
    // the key never orders anything
    h.push_related(Tick(26), Tick(26), 0, b"x", &[7, 0]).expect("any key");
    h.seal().expect("seal");
    assert_eq!(
        refused(h.push_related(Tick(40), Tick(40), 0, b"x", &[7, 0])),
        decrease(5, 7, Neighbour::Before, 8),
        "below the newest sealed item"
    );
    h.push_related(Tick(40), Tick(40), 0, b"x", &[8, 0]).expect("equal is no decrease");
    // late (before the newest final start): to the backfill run, unchecked
    h.push_related(Tick(1), Tick(1), 0, b"late", &[0, 0]).expect("late");
    drop(h);
    let done = w.close(CloseAs::Closed).expect("close");
    assert!(done.backfill.is_some());
}

#[test]
fn a_state_track_takes_no_relation_values() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = common::W::create(root.path(), &common::run_record(34), options(8, 2)).expect("create");
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    let mut def = common::state_track();
    def.relations = related_def().relations;
    assert!(matches!(w.add_events_track(&def), Err(StoreError::Refused(Refused::WrongKind { .. }))));
}

/// A relation the store can't build yet (values for an index only) is refused when the track is added; the run goes
/// on writing and finishes.
#[test]
fn a_relation_not_built_yet_is_refused_when_its_track_is_added() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = common::W::create(root.path(), &common::run_record(36), options(8, 2)).expect("create");
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    let mut def = common::track(2, 1, "index only", "a", EventsDef::INSTANTS);
    def.relations = vec![RelationDefOwned {
        name: "parent".into(),
        target: Some(RelationTarget { run: [7; 16], track: ww_tape::TrackId::new(99) }),
        values: RelationValues::IndexOnly,
        monotone: true,
        index: RelationIndex::Range,
    }];
    let refused = w.add_events_track(&def).expect_err("refused at declaration");
    assert!(
        matches!(refused, StoreError::Describe(ww_tape::open::DescribeError::RelationNotBuilt { track }) if track.get() == 2),
        "{refused:?}"
    );
    let mut h = w.add_events_track(&related_def()).map(|()| w.events.remove(&1).expect("added")).expect("track");
    for start in 0..20 {
        h.push_related(Tick(start), Tick(start), 0, b"x", &[parent_of(start), 0]).expect("push");
    }
    drop(h);
    w.close(CloseAs::Closed).expect("close");
}

const LATENCY: Duration = Duration::from_millis(50);

/// Write `n` related items each logged before the next, stop without a finish; the items with their values.
fn stopped(root: &std::path::Path, o: RunOptions, clock: &AtomicU64, n: i64) -> (eventfull_store::RunDir, Vec<(EventItem, u64, u64)>) {
    let (w, mut h) = related_writer(root, 35, o);
    for i in 0..n {
        h.push_related(Tick(i * 3), Tick(i * 3), 0, &(i as u32).to_le_bytes(), &[parent_of(i * 3), (i % 5) as u64])
            .expect("push");
        clock.fetch_add(u64::try_from(LATENCY.as_nanos()).expect("short"), Ordering::Release);
        w.tick().expect("tick");
    }
    let snap = w.live().snapshot();
    let want = values_of(&snap, &cache());
    let dir = w.dir().expect("a folder").clone();
    drop(h);
    drop(w);
    (dir, want)
}

/// Every item of the related track in `snap` with its parent and key.
fn values_of(snap: &RunSnapshot, cache: &ChunkCache) -> Vec<(EventItem, u64, u64)> {
    let rel = Relations::of_snapshot(snap, &related_def(), cache).expect("relations");
    all_items(snap.tracks.get(&related_id()), cache)
        .into_iter()
        .map(|i| {
            let o = rel.name(Placed::Run(i.ordinal)).expect("held");
            let v = (rel.value(&o, PARENT).expect("parent"), rel.value(&o, KEY).expect("key"));
            (i, v.0.expect("held"), v.1.expect("held"))
        })
        .collect()
}

/// Every item a prefix read takes of `dir` with its values: the chunks', then the live log's.
fn read_values(dir: &eventfull_store::RunDir) -> Vec<(EventItem, u64, u64)> {
    let r = RunReader::open(dir, ReadMode::Prefix).expect("open");
    let rel = match Relations::of_chain(&r.events, None, related_id()) {
        Ok(rel) => rel,
        // cut before the track was described
        Err(StoreError::Refused(Refused::UnknownTrackId { .. })) => return Vec::new(),
        Err(e) => panic!("relations: {e:?}"),
    };
    let mut items = r.events.items(related_id(), None).map(|i| i.items).unwrap_or_default();
    if let Some((first, open)) = r.events.unsealed(related_id()) {
        open.items(first, None, &mut items);
    }
    items
        .into_iter()
        .map(|i| {
            let o = rel.name(Placed::Run(i.ordinal)).expect("held");
            let v = (rel.value(&o, PARENT).expect("parent"), rel.value(&o, KEY).expect("key"));
            (i, v.0.expect("held"), v.1.expect("held"))
        })
        .collect()
}

#[test]
fn values_survive_a_crash_at_every_block_boundary() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(AtomicU64::new(0));
    let mut o = options(8, 0);
    o.cut.chunks = exact_units::Count::new(0);
    o.live_log = Some(LiveLog { latency: LATENCY, clock: LiveClock::Manual(Arc::clone(&clock)) });
    let (dir, want) = stopped(root.path(), o.clone(), &clock, 30);
    assert_eq!(read_values(&dir), want, "the log holds every item with its values");
    let piece = eventfull_store::layout::piece_files(&dir.events())
        .expect("pieces")
        .into_iter()
        .find(|p| p.extension().is_some_and(|e| e == "partial"))
        .expect("an unfinished piece");
    let bytes = std::fs::read(&piece).expect("piece");
    let mut ends = vec![0];
    while let Some(rest) = bytes.get(*ends.last().expect("one")..) {
        let Ok(len) = ww_tape::block_len(rest) else { break };
        let end = ends.last().expect("one") + len;
        if end > bytes.len() {
            break;
        }
        ends.push(end);
    }
    assert!(ends.len() > 10, "a piece of many blocks");
    for &end in &ends {
        for cut in [end, end + 5] {
            if cut > bytes.len() {
                continue;
            }
            let scratch = tempfile::tempdir().expect("scratch");
            let copy = eventfull_store::RunDir::new(scratch.path(), dir.id());
            crate::recover::copy_dir(dir.path(), copy.path());
            let name = piece.file_name().expect("a name");
            std::fs::write(copy.events().join(name), &bytes[..cut]).expect("cut");
            let before = read_values(&copy);
            assert_eq!(before[..], want[..before.len()], "a prefix of what was written, values too, at {cut}");
            match RunWriter::recover(scratch.path(), dir.id(), &o) {
                Ok(_) => {}
                Err(StoreError::Runs(eventfull_store::RunRefused::Unreadable { .. })) => {
                    assert!(before.is_empty(), "cut in the first describe set");
                    continue;
                }
                Err(e) => panic!("recover at {cut}: {e:?}"),
            }
            let after = read_values(&copy);
            assert_eq!(after, before, "recovered at {cut}: every item a reader took, values as written");
        }
    }
}

#[test]
fn a_follower_reads_the_values_of_logged_items() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(AtomicU64::new(0));
    let mut o = options(100, 0);
    o.live_log = Some(LiveLog { latency: LATENCY, clock: LiveClock::Manual(Arc::clone(&clock)) });
    let (w, mut h) = related_writer(root.path(), 36, o);
    for i in 0..5i64 {
        h.push_related(Tick(i), Tick(i), 0, b"x", &[i as u64, 40 + i as u64]).expect("push");
    }
    clock.fetch_add(u64::try_from(LATENCY.as_nanos()).expect("short"), Ordering::Release);
    w.tick().expect("tick");
    let mut f = RunFollower::new(w.dir().expect("a folder"), OpenFiles::new(std::num::NonZeroUsize::new(4).expect("4")));
    f.refresh().expect("refresh");
    let snap = f.snapshot();
    let cache = cache();
    let rel = Relations::of_snapshot(&snap, &related_def(), &cache).expect("relations");
    let third = rel.name(Placed::Run(3)).expect("held");
    assert!(third.is_provisional(), "a logged item is open");
    assert_eq!(rel.value(&third, KEY).expect("key"), Some(43));
    assert_eq!(rel.children(2).expect("children").items.iter().map(ord).collect::<Vec<_>>(), [2]);
    drop(h);
    w.close(CloseAs::Closed).expect("close");
}

#[test]
fn a_reader_beside_the_writer_sees_lookups_equal_to_the_items_pushed_so_far() {
    let root = tempfile::tempdir().expect("scratch");
    let (w, mut h) = related_writer(root.path(), 37, options(4, 3));
    let live = w.live();
    let (to_reader, steps) = std::sync::mpsc::sync_channel::<Vec<Pushed>>(0);
    let (to_writer, acks) = std::sync::mpsc::sync_channel::<Result<(), String>>(0);
    let reader = std::thread::spawn(move || {
        let cache = cache();
        let mut exact = Exact::new();
        while let Ok(model) = steps.recv() {
            let checked =
                check_snapshot(&live.snapshot(), &model, &[(0, 3), (5, 0), (9, 40)], &cache, &mut exact).map_err(|e| e.to_string());
            to_writer.send(checked).expect("the writer waits");
        }
    });
    let mut model = Vec::new();
    // in order, out of order within the window, late, and through seals: the reader checks between every step
    let starts = [10i64, 30, 20, 40, 41, 15, 60, 55, 70, 5, 80, 90, 85, 100, 2];
    for (i, s) in starts.iter().enumerate() {
        let p = Pushed {
            start: *s,
            parent: parent_of(*s),
            key: (i % 3) as u64,
            id: i as u32,
        };
        h.push_related(Tick(p.start), Tick(p.start), 0, &p.id.to_le_bytes(), &[p.parent, p.key])
            .expect("push");
        model.push(p);
        to_reader.send(model.clone()).expect("the reader runs");
        acks.recv().expect("an answer").unwrap_or_else(|e| panic!("after {s}: {e}"));
    }
    drop(to_reader);
    reader.join().expect("the reader ends");
    drop(h);
    w.close(CloseAs::Closed).expect("close");
}

#[test]
fn a_scan_past_its_max_is_refused_not_answered_in_part() {
    let root = tempfile::tempdir().expect("scratch");
    let (w, mut h) = related_writer(root.path(), 38, options(1, 0));
    let n = (eventfull_store::RELATION_SCAN_CHUNKS_MAX as u64).cast_signed() + 1;
    for i in 0..n {
        h.push_related(Tick(i), Tick(i), 0, b"", &[0, 1]).expect("push");
    }
    let cache = cache();
    let snap = w.live().snapshot();
    let rel = Relations::of_snapshot(&snap, &related_def(), &cache).expect("relations");
    let max = eventfull_store::RELATION_SCAN_CHUNKS_MAX;
    assert_eq!(
        refused(rel.find(KEY, 1, 1)),
        Refused::ScanAboveMax { chunks: max + 1, max },
        "the key has no order to search by"
    );
    assert_eq!(rel.find(PARENT, 0, 0).expect("searched").items.len(), n as usize, "a monotone relation is searched");
    assert_eq!(refused(rel.find(CONTEXT, 0, 0)), Refused::NoRelationValues { track: 1, relation: CONTEXT });
    drop(h);
    w.close(CloseAs::Closed).expect("close");
}

/// Track 1 with one relation, `seq`: stored, never decreasing, no index.
fn seq_def() -> TrackDefOwned {
    let mut def = common::track(1, 1, "seq", "a", EventsDef::INSTANTS);
    def.relations = vec![RelationDefOwned {
        name: "seq".into(),
        target: None,
        values: RelationValues::Stored,
        monotone: true,
        index: RelationIndex::None,
    }];
    def
}

#[test]
fn a_damaged_last_chunk_refuses_recovery_until_a_break_is_accepted() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(AtomicU64::new(0));
    let mut o = options(4, 0);
    o.cut.chunks = exact_units::Count::new(1);
    o.live_log = Some(LiveLog { latency: LATENCY, clock: LiveClock::Manual(Arc::clone(&clock)) });
    let mut w = common::W::create(root.path(), &common::run_record(39), o.clone()).expect("create");
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    let mut h = w.add_events_track(&seq_def()).map(|()| w.events.remove(&1).expect("added")).expect("track");
    let id = eventfull_store::describe::track_def_id(&seq_def());
    // two chunks of 64-byte payloads with seq 10..18, then two items only the live log holds
    for i in 0..10u64 {
        h.push_related(Tick(i.cast_signed()), Tick(i.cast_signed()), 0, &[i as u8; 64], &[10 + i])
            .expect("push");
    }
    clock.fetch_add(u64::try_from(LATENCY.as_nanos()).expect("short"), Ordering::Release);
    w.tick().expect("tick");
    let snap = w.live().snapshot();
    let last = snap.tracks[&id].sealed.iter().last().expect("two chunks").clone();
    assert_eq!((last.first_item, snap.tracks[&id].len()), (4, 10));
    let dir = w.dir().expect("a folder").clone();
    drop(h);
    drop(w);
    // a byte of the last chunk's payloads flipped: the chunk fails its check, its seq column is intact
    let (path, _) = crate::damage::agreement::hurt_file(&last, u64::from(last.len) / 2);
    let partial = eventfull_store::layout::piece_files(&dir.events())
        .expect("pieces")
        .into_iter()
        .find(|p| p.extension().is_some_and(|e| e == "partial"))
        .expect("an unfinished piece");
    assert_ne!(path, partial, "the damaged chunk is in a finished piece");
    let before = std::fs::read(&partial).expect("piece");
    let first = RunWriter::recover(root.path(), dir.id(), &o);
    assert_eq!(refused(first), Refused::RelationUnread { track: 1, relation: 0 });
    assert_eq!(std::fs::read(&partial).expect("piece"), before, "a refused recovery writes nothing");
    RunWriter::recover_with(root.path(), dir.id(), &o, eventfull_store::recover::Breaks::Accept).expect("recover with a break");
    // a prefix read lists the damaged chunk: a lookup reaching it is refused, never answered without it
    let r = RunReader::open(&dir, ReadMode::Prefix).expect("open");
    let flags: Vec<bool> = r.events.chunks(id).iter().map(|c| c.relation_break).collect();
    assert_eq!(flags, [false, false, true], "the recovered chunk starts a stretch");
    let rel = Relations::of_chain(&r.events, None, id).expect("relations");
    assert!(matches!(rel.find(0, 12, 19), Err(StoreError::Damaged(_))));
    // a salvage read leaves the damaged chunk out: the stretches before and after the break
    let r = RunReader::open(&dir, ReadMode::Salvage).expect("open");
    let rel = Relations::of_chain(&r.events, None, id).expect("relations");
    let across = rel.find(0, 12, 19).expect("find across the break");
    assert_eq!((across.items.iter().map(ord).collect(), across.break_in_span), (vec![2, 3, 8, 9], true));
    let after = rel.find(0, 18, 19).expect("find after the break");
    assert_eq!((after.items.iter().map(ord).collect(), after.break_in_span), (vec![8, 9], false));
}

/// A run of `store` with record `seed` and `nonce`, its state track's puts `(tick, mode)` and, when `contexts` holds any, track 1
/// with those context relations and one item at 60; finished.
fn context_run(store: &Store, (seed, nonce): (u64, u64), puts: &[(i64, &[u8])], contexts: &[(&str, RelationTarget)]) -> (RunId, TrackId) {
    let mut o = options(8, 0);
    o.nonce = nonce;
    let mut w = common::W::new(store.begin_run(&common::run_record(seed), o).expect("begin"));
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    w.add_events_track(&common::state_track()).expect("state");
    let mut def = common::track(1, 1, "rx", "a", EventsDef::INSTANTS);
    def.relations = contexts
        .iter()
        .map(|(name, target)| RelationDefOwned {
            name: (*name).into(),
            target: Some(*target),
            values: RelationValues::None,
            monotone: false,
            index: RelationIndex::None,
        })
        .collect();
    if !contexts.is_empty() {
        w.add_events_track(&def).expect("track");
    }
    for (t, mode) in puts {
        w.push(2, Tick(*t), Tick(*t), 0, mode).expect("put");
    }
    if !contexts.is_empty() {
        w.push(1, Tick(60), Tick(60), 0, b"x").expect("push");
    }
    let id = w.id();
    w.close(CloseAs::Closed).expect("close");
    (id, eventfull_store::describe::track_def_id(&def))
}

#[test]
fn a_track_is_read_with_the_state_its_context_relations_name() {
    let root = tempfile::tempdir().expect("scratch");
    let store =
        Store::open(StoreRoots::one(root.path()), StoreOptions { session: Some(1), ..StoreOptions::deterministic() }).expect("open");
    let state = common::state_id().0;
    // another run's state track, named by its record
    let (other, _) = context_run(&store, (41, 0), &[(0, b"far")], &[]);
    let record = eventfull_store::run_id(&common::run_record(40), 0).expect("a record").record;
    let here = RelationTarget { run: record, track: ww_tape::TrackId::new(state) };
    let there = RelationTarget {
        run: eventfull_store::read::target_run(other),
        track: ww_tape::TrackId::new(state),
    };
    let nowhere = RelationTarget { run: [9; 16], track: ww_tape::TrackId::new(5) };
    // a put at 30 after the one at 50 is late: it stays in the state track's run and changes the state from 30 on
    let puts: [(i64, &[u8]); 3] = [(10, b"idle"), (50, b"busy"), (30, b"warm")];
    let (run, track) = context_run(
        &store,
        (40, 0),
        &puts,
        &[
            ("context.mode", here),
            ("context.remote", there),
            ("context.gone", nowhere),
            ("contextual", here),
        ],
    );
    let at = |t| {
        let c = store.context_at(run, track, Tick(t)).expect("context");
        let targets: Vec<_> = c.iter().map(|c| (c.relation, c.target)).collect();
        assert_eq!(targets, [(0, here), (1, there), (2, nowhere)], "contextual is no context");
        assert_eq!(
            c[1].state.clone().and_then(common::whole).map(|i| i.payload),
            Some(b"far".to_vec()),
            "read from the other run"
        );
        assert_eq!(c[2].state, None, "no run of the store has that record");
        c[0].state.clone().and_then(common::whole).map(|i| i.payload)
    };
    assert_eq!(
        [at(5), at(10), at(29), at(30), at(49), at(70)],
        [
            None,
            Some(b"idle".to_vec()),
            Some(b"idle".to_vec()),
            Some(b"warm".to_vec()),
            Some(b"warm".to_vec()),
            Some(b"busy".to_vec())
        ]
    );
    // a second run of record 40, with another nonce: which one `here` names is not known
    let (twin, _) = context_run(&store, (40, 1), &[(0, b"twin")], &[]);
    assert_ne!(twin, run);
    assert_eq!(
        refused(store.context_at(run, track, Tick(40))),
        Refused::AmbiguousTarget { run: here.run, claimants: 2 },
        "never picked"
    );
}

/// A spans track, number 1, with no relation: the parent rows by time.
fn spans_def() -> TrackDefOwned {
    common::track(1, 1, "spans", "a", EventsDef { ends: eventfull_core::Ends::Spans, flags: false })
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 96, ..ProptestConfig::default() })]

    /// The item enclosing a span, of the run's items and the late ones, is the one a scan of every item pushed finds:
    /// of those enclosing it, the newest start.
    #[test]
    fn the_enclosing_item_covers_late_items(
        window in 0u32..4,
        items in prop::collection::vec((0i64..30, 0i64..20, 0i64..12), 1..80),
        asks in prop::collection::vec((0i64..400, 0i64..10), 1..8),
    ) {
        let root = tempfile::tempdir().expect("scratch");
        let cache = cache();
        let mut w = common::W::create(root.path(), &common::run_record(41), options(3, window)).expect("create");
        w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
        w.add_events_track(&spans_def()).expect("track");
        let mut pushed = Vec::new();
        for (i, (jitter, len, _)) in items.iter().enumerate() {
            let start = ((i as u64).cast_signed() * 5 - jitter).max(0);
            w.push(1, Tick(start), Tick(start + len), 0, b"").expect("push");
            pushed.push((start, start + len));
        }
        let snap = w.live().snapshot();
        let id = eventfull_store::describe::track_def_id(&spans_def());
        let rel = Relations::of_snapshot(&snap, &spans_def(), &cache).expect("relations");
        let reads = snap.tracks[&id].reads(Arc::clone(&cache)).expect("reads");
        let late = all_items(snap.backfill.as_ref().and_then(|b| b.tracks.get(&id)), &cache);
        let run = all_items(snap.tracks.get(&id), &cache);
        for (s, len) in &asks {
            let span = eventfull_time::TickSpan::new(Tick(*s), Tick(s + len)).expect("a span");
            let (found, scanned) = rel.enclosing(&reads, span).expect("enclosing");
            prop_assert_eq!(scanned.is_some(), snap.backfill.is_some());
            let encloses = |(ps, pe): (i64, i64)| if ps == pe { *s == ps && s + len == ps } else { ps <= *s && s + len <= pe && *s < pe };
            let want = pushed.iter().copied().filter(|p| encloses(*p)).map(|p| p.0).max();
            let got = found.map(|f| {
                let items = if f.run() == snap.run { &run } else { &late };
                items.iter().find(|i| i.ordinal == ord(&f)).expect("held").start
            });
            prop_assert_eq!(got, want, "span {}..{}", s, s + len);
        }
        w.close(CloseAs::Closed).expect("close");
    }
}

/// A lookup reads no backfill chunk that can't hold what it asks: live by the bounds the seal gave each chunk, from
/// the files by the bounds an earlier read learnt, kept with the reader for the lookups after it; and the enclosing
/// item by the chunks' times.
#[test]
fn a_lookup_outside_every_late_value_reads_no_backfill_chunk() {
    let root = tempfile::tempdir().expect("scratch");
    let cache = cache();
    let (w, mut h) = related_writer(root.path(), 42, options(2, 0));
    h.push_related(Tick(1000), Tick(1000), 0, b"run", &[500, 0]).expect("push");
    // eight late items in four backfill chunks, parents 10..18
    for i in 0..8u64 {
        h.push_related(Tick(i.cast_signed()), Tick(i.cast_signed()), 0, b"late", &[10 + i, i % 3])
            .expect("late");
    }
    h.seal().expect("seal");
    let snap = w.live().snapshot();
    let checks = cache.checks();
    let rel = Relations::of_snapshot(&snap, &related_def(), &cache).expect("relations");
    let outside = rel.find(PARENT, 100, 200).expect("find");
    assert_eq!((outside.late.len(), outside.late_scanned), (0, Some(Scanned { chunks: 0, items: 0 })));
    assert_eq!(cache.checks(), checks, "no chunk read");
    let inside = rel.find(PARENT, 12, 13).expect("find");
    assert_eq!(
        (inside.late.len(), inside.late_scanned.map(|s| s.chunks)),
        (2, Some(1)),
        "only the chunk holding 12 and 13"
    );
    let id = related_id();
    let reads = snap.tracks[&id].reads(Arc::clone(&cache)).expect("reads");
    let (found, scanned) = rel.enclosing(&reads, eventfull_time::TickSpan::instant(Tick(5000))).expect("enclosing");
    assert_eq!((found, scanned.map(|s| s.chunks)), (None, Some(0)), "every late item ends before it");
    drop(h);
    let done = w.close(CloseAs::Closed).expect("close");
    let main = RunReader::open(done.dir.as_ref().expect("a folder"), ReadMode::Prefix).expect("open");
    let back = RunReader::open(done.backfill.as_ref().expect("late items").dir.as_ref().expect("a folder"), ReadMode::Prefix)
        .expect("open backfill");
    let scanned = || {
        let rel = Relations::of_chain(&main.events, Some(&back.events), id).expect("relations");
        rel.find(PARENT, 100, 200).expect("find").late_scanned.map(|s| s.chunks)
    };
    assert_eq!(scanned(), Some(4), "the files' first lookup learns each chunk's bounds");
    assert_eq!(scanned(), Some(0), "a later lookup, by a new lookups object of the same reader, reads none");
}

/// A chunk a lookup read is asked for its verdict at each read after: once another read found it bad, the same
/// lookups object refuses, never answering from the copy it read before.
#[test]
fn a_chunk_found_bad_after_a_lookup_read_it_is_refused() {
    let root = tempfile::tempdir().expect("scratch");
    let (w, mut h) = related_writer(root.path(), 43, options(2, 0));
    for i in 0..6u64 {
        h.push_related(Tick(i.cast_signed()), Tick(i.cast_signed()), 0, &[i as u8; 64], &[i, 0])
            .expect("push");
    }
    h.seal().expect("seal");
    let first = w.live().snapshot().tracks[&related_id()].sealed.iter().next().expect("a chunk").clone();
    drop(h);
    let done = w.close(CloseAs::Closed).expect("close");
    let r = RunReader::open(done.dir.as_ref().expect("a folder"), ReadMode::Prefix).expect("open");
    let rel = Relations::of_chain(&r.events, None, related_id()).expect("relations");
    assert_eq!(rel.find(PARENT, 0, 5).expect("find").items.iter().map(ord).collect::<Vec<_>>(), [0, 1, 2, 3, 4, 5]);
    let second = rel.name(Placed::Run(1)).expect("held");
    crate::damage::agreement::hurt_file(&first, u64::from(first.len) / 2);
    // a verify reads the chunk's bytes again and finds it bad; a read after keeps no copy of a chunk found bad
    let verified = r.events.event_reads(related_id()).expect("reads").verify(0..6).expect("verify");
    assert_eq!(verified.damaged.len(), 1);
    let read = r.events.items(related_id(), None).expect("items");
    assert!(read.stopped.is_some() && read.items.is_empty(), "a prefix read stops at the first chunk");
    assert!(
        matches!(rel.find(PARENT, 0, 5), Err(StoreError::Damaged(_))),
        "the verdict is asked before each read"
    );
    assert!(matches!(rel.value(&second, KEY), Err(StoreError::Damaged(_))));
    assert_eq!(
        rel.find(PARENT, 4, 5).expect("a chunk not reached").items.iter().map(ord).collect::<Vec<_>>(),
        [4, 5]
    );
}
