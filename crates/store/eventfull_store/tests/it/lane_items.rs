//! The items of lanes with their stamps (CORE-288): what is read again, pages of one version, limits. Random histories are in
//! `eventfull_store_ops`.

use std::io::{Read, Seek, SeekFrom, Write};
use std::sync::atomic::{AtomicBool, Ordering};

use eventfull_core::{EventsDef, FactRef, RunId, TrackId};
use eventfull_store::{
    ASK_CLOCKS_MAX, ASK_LANES_MAX, ASK_RANGES_MAX, Aborted, Apart, ClockRanges, CloseAs, HoleWhy, ItemsAsk, ItemsPage, ItemsRefused,
    LaneAsk, LaneEnd, LaneItems, LaneItemsLimits, LaneRanges, LaneStamp, LaneTrack, MemoryBound, PageToken, RunRefused, Store, StoreError,
    StoreOptions, StoreWriter,
};
use eventfull_time::{Tick, TickSpan};
use exact_units::{Bytes, Count, Nanos};

use crate::common::{self, DEV, HOST, on_both};
use crate::live::options;

const NOW: Nanos<u64> = Nanos::new(0);

/// Chunks of 8 items.
const CHUNK: u32 = 8;

fn track(n: u32) -> ww_tape::TrackDefOwned {
    common::track(n, 1, "rx", &n.to_string(), EventsDef::INSTANTS)
}

fn track_id(n: u32) -> TrackId {
    eventfull_store::describe::track_def_id(&track(n))
}

/// A run being written with tracks 1 and up to `tracks`, one item at each of `starts` in each.
fn begun(store: &Store, seed: u64, tracks: u32, starts: std::ops::Range<i64>) -> common::W<StoreWriter> {
    let mut w = common::W::new(store.begin_run(&common::run_record(seed), options(CHUNK, 0)).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    for n in 1..=tracks {
        w.add_events_track(&track(n)).expect("track");
        for t in starts.clone() {
            w.push(n, Tick(t), Tick(t), 0, &t.to_le_bytes()).expect("push");
        }
    }
    w
}

/// That run closed and put.
fn closed(store: &Store, seed: u64, tracks: u32, starts: std::ops::Range<i64>) -> RunId {
    let w = begun(store, seed, tracks, starts);
    let run = w.id();
    w.close(CloseAs::Closed).expect("close");
    store.set_current(run).expect("put");
    run
}

fn puts_of(store: &Store, run: RunId) -> Vec<FactRef> {
    store.project().state().puts.keys().copied().filter(|p| p.run == run).collect()
}

/// Take every put of `run` back and hide it.
fn hide(store: &Store, run: RunId) {
    for put in puts_of(store, run) {
        store.undo_entry(eventfull_core::EntryRef::Fact(put)).expect("undone");
    }
    store.delete_run(run).expect("hidden");
}

fn ask(lanes: &[(u32, Option<LaneStamp>)], ranges: LaneRanges) -> ItemsAsk {
    let lanes = lanes
        .iter()
        .map(|(n, stamp)| LaneAsk { lane: LaneTrack::of(track_id(*n)), stamp: *stamp })
        .collect();
    ItemsAsk { lanes, apart: Apart::new(), ranges }
}

fn ranges(of: impl IntoIterator<Item = (i64, i64)>) -> LaneRanges {
    let ranges = of.into_iter().map(|(a, b)| TickSpan::new(Tick(a), Tick(b)).expect("ordered")).collect();
    LaneRanges::Of(vec![ClockRanges { clock: HOST, ranges }])
}

fn pages_of(items: u32) -> LaneItemsLimits {
    LaneItemsLimits { page_items_max: Count::new(items), ..LaneItemsLimits::default() }
}

/// The starts given of each part, and its end.
fn parts(page: &ItemsPage) -> Vec<(u32, Vec<i64>, Option<LaneEnd>)> {
    page.parts
        .iter()
        .map(|p| (p.lane, p.items.iter().map(|i| i.start).collect(), p.end.clone()))
        .collect()
}

fn stamp(end: Option<&LaneEnd>) -> LaneStamp {
    match end {
        Some(LaneEnd::Whole(s) | LaneEnd::Same(s)) => *s,
        end => panic!("no stamp: {end:?}"),
    }
}

/// Ask in one page; the stamp of each lane.
fn stamps(lanes: &LaneItems, asked: &ItemsAsk) -> Vec<LaneStamp> {
    let page = lanes.ask(asked, NOW).expect("answered");
    assert_eq!(page.next, None, "one page");
    page.parts.iter().map(|p| stamp(p.end.as_ref())).collect()
}

on_both! {
fn only_the_lanes_touched_are_read_again(b) {
    let root = common::At::new(b);
    let store = root.store(StoreOptions::deterministic());
    let old = closed(&store, 1, 3, 0..40);
    let lanes = store.lane_items(LaneItemsLimits::default());
    let of = |s: &[LaneStamp]| ask(&[(1, s.first().copied()), (2, s.get(1).copied()), (3, s.get(2).copied())], LaneRanges::All);
    let first = stamps(&lanes, &of(&[]));
    let read = lanes.stats();
    assert_eq!((read.lanes_read, read.lanes_same, read.chunk_decodes), (3, 0, 15), "5 chunks of each");

    // nothing changed: no chunk is read, also by an ask for tracks that an entry of another one moved past
    assert_eq!(stamps(&lanes, &of(&first)), first);
    let new = {
        let w = begun(&store, 2, 1, 10..26);
        let run = w.id();
        w.close(CloseAs::Closed).expect("close");
        run
    };
    assert_eq!(stamps(&lanes, &of(&first)), first, "a run no lane shows");
    let warm = lanes.stats();
    assert_eq!((warm.lanes_read, warm.lanes_same, warm.chunk_decodes, warm.bytes_read), (3, 6, 15, read.bytes_read));

    let put = store.put(new, &[track_id(1)], None, Aborted::Refuse).expect("put");
    let page = lanes.ask(&of(&first), NOW).expect("answered");
    let over = stamp(page.parts[0].end.as_ref());
    assert!(matches!(page.parts[0].end, Some(LaneEnd::Whole(_))));
    assert_ne!(over, first[0]);
    let same = |n: usize| Some(LaneEnd::Same(first[n]));
    assert_eq!(parts(&page)[1..], [(1, vec![], same(1)), (2, vec![], same(2))]);
    let after = lanes.stats();
    assert_eq!((after.lanes_read, after.lanes_same), (4, 8), "the track put alone");
    assert!(after.chunk_decodes > warm.chunk_decodes);
    assert!(after.chunk_decodes <= warm.chunk_decodes + 7, "the chunks of its two layers");

    // the put undone, the items are as before, and so is the stamp
    store.withdraw(put, &[track_id(1)]).expect("withdrawn");
    assert_eq!(stamps(&lanes, &of(&first)), first);
    assert_eq!(lanes.stats().chunk_decodes, after.chunk_decodes);
    hide(&store, old);
    let page = lanes.ask(&of(&first), NOW).expect("answered");
    assert!(page.parts.iter().all(|p| p.items.is_empty() && matches!(p.end, Some(LaneEnd::Whole(_)))), "{page:?}");
}
}

on_both! {
fn a_run_being_written_moves_the_stamps_of_the_tracks_it_pushes(b) {
    let root = common::At::new(b);
    let store = root.store(StoreOptions::deterministic());
    let mut w = begun(&store, 1, 2, 0..20);
    store.set_current(w.id()).expect("put");
    let lanes = store.lane_items(LaneItemsLimits::default());
    let of = |s: &[LaneStamp]| ask(&[(1, s.first().copied()), (2, s.get(1).copied())], LaneRanges::All);
    let first = stamps(&lanes, &of(&[]));
    w.push(2, Tick(20), Tick(20), 0, b"new").expect("push");
    let page = lanes.ask(&of(&first), NOW).expect("answered");
    assert_eq!(parts(&page)[0], (0, vec![], Some(LaneEnd::Same(first[0]))));
    assert_eq!(page.parts[1].items.len(), 21);
    // the close makes open items sealed ones: they have other names
    let second = stamps(&lanes, &of(&[]));
    w.close(CloseAs::Closed).expect("close");
    let closed = stamps(&lanes, &of(&[]));
    assert!(second.iter().zip(&closed).all(|(a, b)| a != b));
}
}

on_both! {
fn the_pages_of_an_ask_are_of_its_version(b) {
    let root = common::At::new(b);
    let store = root.store(StoreOptions::deterministic());
    let mut w = begun(&store, 1, 2, 0..20);
    store.set_current(w.id()).expect("put");
    let lanes = store.lane_items(pages_of(8));
    let asked = ask(&[(1, None), (2, None)], LaneRanges::All);
    let first = lanes.ask(&asked, NOW).expect("answered");
    assert_eq!(parts(&first), [(0, (0..8).collect(), None)]);

    // pushes, a close and a put over it, none of which shows in the pages
    w.push(1, Tick(20), Tick(20), 0, b"new").expect("push");
    w.close(CloseAs::Closed).expect("close");
    closed(&store, 2, 2, 5..9);
    assert!(store.project().version() > first.version);
    let mut given = vec![Vec::new(); 2];
    let (mut next, mut pages) = (first.next, 1);
    first.parts.iter().for_each(|p| given[p.lane as usize].extend(p.items.iter().map(|i| i.start)));
    while let Some(token) = next {
        let page = lanes.page(&token, NOW).expect("held");
        if page.next.is_some() {
            assert_eq!(lanes.page(&token, NOW).expect("held"), page, "the same page again");
        }
        assert_eq!(page.version, first.version);
        page.parts.iter().for_each(|p| given[p.lane as usize].extend(p.items.iter().map(|i| i.start)));
        next = page.next;
        pages += 1;
    }
    assert_eq!(given, [(0..20).collect::<Vec<_>>(), (0..20).collect()]);
    assert!(pages >= 5, "{pages} pages of 8 items");
    assert_eq!(lanes.held(), 0, "let go of with its last page");
}
}

#[test]
fn a_version_no_longer_held_is_refused() {
    let root = common::At::file();
    let store = root.store(StoreOptions::deterministic());
    let run = closed(&store, 1, 1, 0..40);
    let limits = LaneItemsLimits {
        asks_held_max: Count::new(2),
        held: Nanos::new(100),
        ..pages_of(8)
    };
    let lanes = store.lane_items(limits);
    let asked = ask(&[(1, None)], LaneRanges::All);
    let next = |now| lanes.ask(&asked, Nanos::new(now)).expect("answered").next.expect("more pages");
    let is_gone = |t: &PageToken, now| matches!(lanes.page(t, Nanos::new(now)), Err(ItemsRefused::VersionGone));

    let (a, b) = (next(0), next(10));
    let a = lanes.page(&a, Nanos::new(50)).expect("held").next.expect("more pages");
    let c = next(60);
    assert!(is_gone(&b, 60), "the one longest unused goes past the limit");
    assert!(!is_gone(&a, 150), "100 after its last page");
    assert!(is_gone(&c, 161), "101 after it was asked");
    assert_eq!(lanes.held(), 1);

    // a run that pages hold is not compacted away
    hide(&store, run);
    let compacted = || store.compact_runs(&[run]).map(drop);
    assert!(matches!(compacted(), Err(StoreError::Runs(RunRefused::Held { .. }))), "held by the pages");
    lanes.let_go_all();
    assert_eq!(lanes.held(), 0);
    compacted().expect("nobody holds it");
    assert!(is_gone(&a, 161));
}

#[test]
fn a_token_that_no_page_gave_is_refused() {
    let root = common::At::new(common::Backing::Memory);
    let store = root.store(StoreOptions::deterministic());
    closed(&store, 1, 1, 0..40);
    let lanes = store.lane_items(pages_of(8));
    let good = lanes
        .ask(&ask(&[(1, None), (9, None)], LaneRanges::All), NOW)
        .expect("answered")
        .next
        .expect("more pages");
    let bad = [
        PageToken { lane: 2, ..good },
        PageToken { lane: u32::MAX, read: u32::MAX, steps: u64::MAX, ..good },
        PageToken { read: 1, ..good },
        PageToken { read: 2, steps: 0, ..good },
        PageToken { steps: 41, ..good },
        PageToken { steps: u64::MAX, ..good },
    ];
    for token in bad {
        let got = lanes.page(&token, NOW);
        assert!(matches!(got, Err(ItemsRefused::Token)), "{token:?}: {got:?}");
    }
    let other = PageToken { ask: [7; 16], ..good };
    assert!(matches!(lanes.page(&other, NOW), Err(ItemsRefused::VersionGone)));
    assert!(lanes.page(&good, NOW).is_ok(), "the ask is held still");
}

/// Items dropped by a memory bound between two pages: the version can't be given any more, and no page says less.
#[test]
fn pages_whose_items_were_dropped_are_refused_not_mixed() {
    let store = Store::memory(StoreOptions::deterministic(), MemoryBound::dropping(1 << 20)).expect("memory");
    let mut w = common::W::new(store.begin_run(&common::run_record(1), options(CHUNK, 0)).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_events_track(&track(1)).expect("track");
    store.set_current(w.id()).expect("put");
    let mut push = |ticks: std::ops::Range<i64>| {
        for t in ticks {
            // bytes no codec makes small
            let payload: Vec<u8> = (0..128i64)
                .flat_map(|i| blake3::hash(&(t * 128 + i).to_le_bytes()).as_bytes()[..32].to_vec())
                .collect();
            w.push(1, Tick(t), Tick(t), 0, &payload).expect("push");
        }
    };
    push(0..100);
    let lanes = store.lane_items(pages_of(20));
    let asked = ask(&[(1, None)], LaneRanges::All);
    let token = lanes.ask(&asked, NOW).expect("answered").next.expect("more pages");
    push(100..1000);
    assert!(matches!(lanes.page(&token, NOW), Err(ItemsRefused::VersionGone)));
    // asked anew, what was dropped is told
    let page = lanes.ask(&asked, NOW).expect("answered");
    let holes = &page.parts[0].holes;
    assert!(holes.iter().any(|h| matches!(h.why, HoleWhy::Evicted(_))), "{holes:?}");
}

/// 1,024 ranges in a few chunks decode each chunk once, and one range more is refused.
#[test]
fn near_ranges_read_a_chunk_once() {
    let root = common::At::file();
    let store = root.store(StoreOptions::deterministic());
    closed(&store, 1, 1, 0..4096);
    let lanes = store.lane_items(LaneItemsLimits::default());
    let most = i64::try_from(ASK_RANGES_MAX).expect("small");
    let page = lanes.ask(&ask(&[(1, None)], ranges((0..most).map(|n| (2 * n, 2 * n)))), NOW).expect("answered");
    assert_eq!(parts(&page)[0].1, (0..most).map(|n| 2 * n).collect::<Vec<_>>());
    let chunks = 2 * u64::try_from(most).expect("small") / u64::from(CHUNK);
    assert_eq!(lanes.stats().chunk_decodes, chunks);

    // far ones do not read what lies between them
    lanes.ask(&ask(&[(1, None)], ranges([(4000, 4001), (16, 17)])), NOW).expect("answered");
    assert_eq!(lanes.stats().chunk_decodes, chunks + 2);
}

/// More lanes, clocks or ranges than one ask may have are refused, each by its name.
#[test]
fn an_ask_past_a_limit_is_refused() {
    let root = common::At::new(common::Backing::Memory);
    let store = root.store(StoreOptions::deterministic());
    let lanes = store.lane_items(LaneItemsLimits::default());
    let most = i64::try_from(ASK_RANGES_MAX).expect("small");
    let many = lanes.ask(&ask(&[(1, None)], ranges((0..=most).map(|n| (n, n)))), NOW);
    assert!(matches!(many, Err(ItemsRefused::TooManyRanges { ranges }) if ranges == ASK_RANGES_MAX + 1));
    // those of every clock count
    let half = |clock, n: i64| ClockRanges {
        clock,
        ranges: (0..n).map(|n| TickSpan::new(Tick(n), Tick(n)).expect("ordered")).collect(),
    };
    let many = lanes.ask(&ask(&[(1, None)], LaneRanges::Of(vec![half(HOST, most / 2), half(DEV, most / 2 + 1)])), NOW);
    assert!(matches!(many, Err(ItemsRefused::TooManyRanges { ranges }) if ranges == ASK_RANGES_MAX + 1));
    let many = lanes.ask(&ask(&[(1, None)], LaneRanges::Of(vec![half(HOST, 0); ASK_CLOCKS_MAX + 1])), NOW);
    assert!(matches!(many, Err(ItemsRefused::TooManyClocks { clocks }) if clocks == ASK_CLOCKS_MAX + 1));
    let many = lanes.ask(&ask(&vec![(1, None); ASK_LANES_MAX + 1], LaneRanges::All), NOW);
    assert!(matches!(many, Err(ItemsRefused::TooManyLanes { lanes }) if lanes == ASK_LANES_MAX + 1));
}

/// An item above the bytes of a page comes alone, and every page brings the answer on.
#[test]
fn a_page_holds_its_bytes_or_one_item() {
    let root = common::At::new(common::Backing::Memory);
    let store = root.store(StoreOptions::deterministic());
    let mut w = begun(&store, 1, 1, 0..3);
    w.push(1, Tick(3), Tick(3), 0, &[1; 5000]).expect("push");
    w.push(1, Tick(4), Tick(4), 0, b"small").expect("push");
    store.set_current(w.id()).expect("put");
    for items in [0, 1, 100] {
        let lanes = store.lane_items(LaneItemsLimits { page_bytes_max: Bytes::new(1000), ..pages_of(items) });
        let mut page = lanes.ask(&ask(&[(1, None)], ranges([(0, 2), (3, 9)])), NOW).expect("answered");
        let mut given = Vec::new();
        for _ in 0..20 {
            given.extend(page.parts.iter().flat_map(|p| &p.items).map(|i| i.start));
            assert!(page.parts.iter().map(|p| p.items.len()).sum::<usize>() <= items.max(1) as usize);
            let Some(next) = page.next else { break };
            page = lanes.page(&next, NOW).expect("held");
        }
        assert_eq!((given, page.next), (vec![0, 1, 3, 4], None), "pages of {items}");
    }
}

/// Flip a byte in the middle of chunk `n` of track 1 of `run`, a closed run of the project in `root`.
fn damage_chunk(root: &std::path::Path, run: RunId, n: usize) {
    let r = common::RunAt::new(root, run).open(eventfull_store::ReadMode::Prefix).expect("read");
    let c = r.events.chunks(track_id(1)).expect("chunks")[n];
    drop(r);
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(common::project_path(root))
        .expect("the file");
    let at = c.offset + u64::from(c.len / 2);
    let mut byte = [0];
    file.seek(SeekFrom::Start(at)).expect("seek");
    file.read_exact(&mut byte).expect("read");
    file.seek(SeekFrom::Start(at)).expect("seek");
    file.write_all(&[byte[0] ^ 0xff]).expect("damaged");
}

/// Damage found by the read itself: that stamp stands for nothing, the next one does.
#[test]
fn damage_found_by_a_read_is_told_and_then_stands() {
    let root = common::At::file();
    // no chunk is kept, so that each ask reads the file
    let options = || StoreOptions { chunk_cache_bytes: 0, ..StoreOptions::deterministic() };
    let store = root.store(options());
    let run = closed(&store, 1, 1, 0..40);
    store.close().expect("close");

    let store = root.store(options());
    let lanes = store.lane_items(LaneItemsLimits::default());
    let read = |stamp| {
        let page = lanes.ask(&ask(&[(1, stamp)], LaneRanges::All), NOW).expect("answered");
        let part = page.parts.into_iter().next().expect("a lane");
        let damaged = part.holes.iter().filter(|h| matches!(h.why, HoleWhy::Damaged(_))).count();
        (part.items.len(), damaged, part.end)
    };
    let (items, holes, whole) = read(None);
    assert_eq!((items, holes), (40, 0));
    damage_chunk(root.path(), run, 1);
    let (items, holes, end) = read(None);
    assert_eq!((items, holes), (32, 1));
    assert_ne!(stamp(end.as_ref()), stamp(whole.as_ref()), "other items under the stamp of the whole ones");
    let (items, holes, again) = read(Some(stamp(end.as_ref())));
    assert_eq!((items, holes), (32, 1), "read once more: {again:?}");
    assert_eq!(read(Some(stamp(again.as_ref()))), (0, 0, Some(LaneEnd::Same(stamp(again.as_ref())))));
}

/// A lane pinned to a run reads it though no layer shows it; one deleted, and one nobody knows, is told and fails no other.
#[test]
fn a_pinned_run_is_read_by_itself() {
    let root = common::At::file();
    let store = root.store(StoreOptions::deterministic());
    let old = closed(&store, 1, 1, 0..4);
    let new = closed(&store, 2, 1, 2..8);
    for put in puts_of(&store, old) {
        store.withdraw(put, &[track_id(1)]).expect("withdrawn");
    }
    let lanes = store.lane_items(LaneItemsLimits::default());
    let nobody = RunId { nonce: 1, ..old };
    let asked = |stamp| ItemsAsk {
        lanes: [None, Some(old), Some(new), Some(nobody)]
            .map(|run| LaneAsk { lane: LaneTrack { run, ..LaneTrack::of(track_id(1)) }, stamp })
            .to_vec(),
        apart: Apart::new(),
        ranges: LaneRanges::All,
    };
    let page = lanes.ask(&asked(None), NOW).expect("answered");
    let starts: Vec<Vec<i64>> = parts(&page).into_iter().map(|p| p.1).collect();
    assert_eq!(starts, [vec![2, 3, 4, 5, 6, 7], vec![0, 1, 2, 3], vec![2, 3, 4, 5, 6, 7], vec![]]);
    let is_told = |p: &eventfull_store::LanePart| matches!(p.end, Some(LaneEnd::Failed { .. })) || !p.holes.is_empty();
    assert!(is_told(&page.parts[3]), "{:?}", page.parts[3]);
    // the stamp of one lane stands for no other, also where both give the same
    let again = lanes.ask(&asked(Some(stamp(page.parts[0].end.as_ref()))), NOW).expect("answered");
    let same: Vec<bool> = again.parts.iter().map(|p| matches!(p.end, Some(LaneEnd::Same(_)))).collect();
    assert_eq!(same, [true, false, false, false]);
    store.delete_run(old).expect("hidden");
    let page = lanes.ask(&asked(None), NOW).expect("answered");
    assert!(page.parts[1].items.is_empty() && is_told(&page.parts[1]), "{:?}", page.parts[1]);
}

/// A series holds no items, and ranges of another clock are never read as the track's.
#[test]
fn other_kinds_and_clocks_are_named() {
    let root = common::At::new(common::Backing::Memory);
    let store = root.store(StoreOptions::deterministic());
    let mut w = begun(&store, 1, 1, 0..4);
    let series = crate::series::voltage();
    w.add_series_track(&series, Tick(0), eventfull_store::default_codec(ww_tape::ElementDesc::of(ww_tape::Element::I32)))
        .expect("series");
    w.push_samples(series.number.get(), &crate::series::wave_i32(100, 1)).expect("samples");
    store.set_current(w.id()).expect("put");
    let lanes = store.lane_items(LaneItemsLimits::default());
    let of_series = LaneTrack::of(eventfull_store::describe::track_def_id(&series));
    let span = TickSpan::new(Tick(0), Tick(9)).expect("ordered");
    let asked = ItemsAsk {
        lanes: vec![LaneTrack::of(track_id(1)).into(), of_series.into()],
        apart: Apart::new(),
        ranges: LaneRanges::Of(vec![ClockRanges { clock: DEV, ranges: vec![span] }]),
    };
    let page = lanes.ask(&asked, NOW).expect("answered");
    assert_eq!(
        parts(&page),
        [
            (0, vec![], Some(LaneEnd::OtherClock { clock: HOST })),
            (1, vec![], Some(LaneEnd::OtherKind))
        ]
    );
}

/// Ends the writer also where an assertion fails.
struct Stops<'a>(&'a AtomicBool);

impl Drop for Stops<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// A put of two tracks made again and again beside the asks: both lanes show it or neither, and the page's version says which.
#[test]
fn lanes_taken_beside_entries_are_of_one_version() {
    let root = common::At::new(common::Backing::Memory);
    let store = root.store(StoreOptions::deterministic());
    closed(&store, 1, 2, 0..20);
    let w = begun(&store, 2, 2, 5..9);
    let over = w.id();
    w.close(CloseAs::Closed).expect("close");
    let lanes = store.lane_items(LaneItemsLimits::default());
    let asked = ask(&[(1, None), (2, None)], LaneRanges::All);
    let put_from = store.project().version();
    let is_enough = AtomicBool::new(false);
    std::thread::scope(|s| {
        s.spawn(|| {
            while !is_enough.load(Ordering::Relaxed) {
                let both = [track_id(1), track_id(2)];
                let put = store.put(over, &both, None, Aborted::Refuse).expect("put");
                store.withdraw(put, &both).expect("withdrawn");
            }
        });
        let _stops = Stops(&is_enough);
        let mut versions = std::collections::BTreeSet::new();
        // bounded, so that a writer that failed ends the test too
        for _ in 0..1_000_000 {
            if versions.len() >= 200 {
                break;
            }
            let page = match lanes.ask(&asked, NOW) {
                Ok(page) => page,
                Err(ItemsRefused::Moving) => continue,
                Err(e) => panic!("{e}"),
            };
            versions.insert(page.version);
            let shows = |n: usize| page.parts[n].items.iter().any(|i| i.layer == over);
            let is_put = (page.version - put_from) % 2 == 1;
            assert_eq!((shows(0), shows(1)), (is_put, is_put), "version {}", page.version);
        }
        assert!(versions.len() >= 200, "{} versions seen", versions.len());
    });
}
