//! A gap on an events track: what the track recorded nothing over is a hole for reads and owned by no layer of its
//! run, kept by the project file across a reopen, and seen by a store following the file.

use eventfull_core::{ClockSpan, Ends, EventsDef, RunId, TrackId};
use eventfull_store::{
    Aborted, CloseAs, Covered, EventsChain, EventsOptions, Follow, Hole, HoleWhy, ItemRule, Owner, Refused, Store, StoreError,
    StoreOptions, TrackState,
};
use eventfull_time::{Tick, TickSpan};
use ww_tape::TrackDefOwned;

use crate::common::{self, W};

const SPANS: EventsDef = EventsDef { ends: Ends::Spans, flags: false };

fn rx() -> TrackDefOwned {
    common::track(1, 1, "rx", "a", SPANS)
}

fn rx_id() -> TrackId {
    eventfull_store::describe::track_def_id(&rx())
}

fn span(a: i64, b: i64) -> TickSpan {
    TickSpan::new(Tick(a), Tick(b)).expect("ordered")
}

/// A run of `seed` in `store` with the rx track, in the project file or a stream file of its own.
fn begin(store: &Store, seed: u64, chain: EventsChain) -> W<eventfull_store::StoreWriter> {
    let mut w = W::new(store.begin_run(&common::run_record(seed), crate::live::options(4, 0)).expect("begin"));
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    let h = w.add_events_track_with(&rx(), EventsOptions { window: None, chain }).expect("track");
    w.events.insert(1, h);
    w
}

/// Push items starting at `starts`, each 5 ticks long.
fn push(w: &mut W<eventfull_store::StoreWriter>, starts: impl IntoIterator<Item = i64>) {
    for s in starts {
        w.push(1, Tick(s), Tick(s + 5), 0, &s.to_le_bytes()).expect("push");
    }
}

fn owner(run: RunId) -> Owner {
    Owner { run, state: TrackState::Present }
}

fn starts(store: &Store) -> (Vec<i64>, Vec<Hole>) {
    let read = store.timeline().expect("timeline").track(rx_id()).expect("track").items(None).expect("items");
    (read.items.iter().map(|i| i.start).collect(), read.holes)
}

crate::common::on_both! {
/// A gap seals the open items and starts at their end; items in it are refused, the run owns none of its ticks and a
/// read gives it as a hole between the items on either side.
fn a_gap_is_a_hole_no_layer_owns(b) {
    let root = common::At::new(b);
    let store = root.store(StoreOptions::deterministic());
    let mut w = begin(&store, 1, EventsChain::Shared);
    let run = w.id();
    push(&mut w, (0..10).map(|i| i * 10));
    let h = w.events.get_mut(&1).expect("rx");
    assert_eq!(h.gap(Tick(500)).expect("gap"), Some(span(95, 500)));
    assert_eq!(h.live().snapshot().sealed_items(), 10, "the open items sealed first");
    let refused = h.push(Tick(300), Tick(301), 0, b"x").expect_err("refused");
    assert!(
        matches!(refused, StoreError::Refused(Refused::BadItem { why: ItemRule::InGap { from: 95, to: 500 }, .. })),
        "{refused:?}"
    );
    assert_eq!(h.gap(Tick(90)).expect("not past the end"), None);
    push(&mut w, (0..10).map(|i| 500 + i * 10));
    w.close(CloseAs::Closed).expect("close");
    store.set_current(run).expect("current");

    let t = store.timeline().expect("timeline");
    assert_eq!(
        t.coverage(rx_id(), span(0, 1000)).expect("coverage"),
        [
            Covered { span: span(0, 95), owner: Some(owner(run)) },
            Covered { span: span(95, 500), owner: None },
            Covered { span: span(500, 595), owner: Some(owner(run)) },
            Covered { span: span(595, 1000), owner: None },
        ]
    );
    let (got, holes) = starts(&store);
    assert_eq!(got, (0..10).map(|i| i * 10).chain((0..10).map(|i| 500 + i * 10)).collect::<Vec<_>>());
    assert_eq!(holes, [Hole { layer: run, run, span: span(95, 500), why: HoleWhy::Gap }]);
    let part = t.track(rx_id()).expect("track").items(Some(span(200, 520))).expect("items");
    assert_eq!(part.holes, [Hole { layer: run, run, span: span(200, 500), why: HoleWhy::Gap }]);
    assert_eq!(part.items.iter().map(|i| i.start).collect::<Vec<_>>(), [500, 510]);
    // a range that only meets the gap at an end holds none of its ticks
    for beside in [span(500, 520), span(80, 95)] {
        assert_eq!(t.track(rx_id()).expect("track").items(Some(beside)).expect("items").holes, [], "{beside:?}");
    }
}
}

crate::common::on_both! {
/// A layer below a ranged put shows through the run's gap: its items read there and no hole is given. An unranged put
/// hides every layer below it, so its gaps are owned by none.
fn a_layer_below_shows_through_a_gap(b) {
    let root = common::At::new(b);
    let store = root.store(StoreOptions::deterministic());
    let mut below = begin(&store, 2, EventsChain::Shared);
    let old = below.id();
    push(&mut below, (0..100).map(|i| i * 10));
    below.close(CloseAs::Closed).expect("close");
    store.set_current(old).expect("current");

    let mut w = begin(&store, 3, EventsChain::Shared);
    let run = w.id();
    push(&mut w, [0, 100]);
    w.events.get_mut(&1).expect("rx").gap(Tick(400)).expect("gap");
    push(&mut w, [400, 600]);
    w.close(CloseAs::Closed).expect("close");
    let range = ClockSpan { clock: common::HOST, span: span(0, 800) };
    store.put(run, &[rx_id()], Some(range), Aborted::Refuse).expect("a ranged put");

    let cover = store.timeline().expect("timeline").coverage(rx_id(), span(0, 1000)).expect("coverage");
    assert_eq!(
        cover,
        [
            Covered { span: span(0, 105), owner: Some(owner(run)) },
            Covered { span: span(105, 400), owner: Some(owner(old)) },
            Covered { span: span(400, 800), owner: Some(owner(run)) },
            Covered { span: span(800, 995), owner: Some(owner(old)) },
            Covered { span: span(995, 1000), owner: None },
        ]
    );
    let (got, holes) = starts(&store);
    assert_eq!(holes, []);
    let want: Vec<i64> = [0, 100].into_iter().chain((11..40).map(|i| i * 10)).chain([400, 600]).chain((80..100).map(|i| i * 10)).collect();
    assert_eq!(got, want);

    store.set_current(run).expect("an unranged put");
    let cover = store.timeline().expect("timeline").coverage(rx_id(), span(0, 1000)).expect("coverage");
    assert_eq!(cover.get(1), Some(&Covered { span: span(105, 400), owner: None }));
    assert_eq!(starts(&store).1, [Hole { layer: run, run, span: span(105, 400), why: HoleWhy::Gap }]);
}
}

crate::common::on_both_layouts! {
/// A gap said in one session holds after the store opens again; a reopened track's gap starts where its sealed items
/// end, the same in a stream file of its own.
fn a_gap_outlives_the_session_and_a_reopen_starts_one_at_the_sealed_end() {
    for chain in [EventsChain::Shared, crate::common::own_events()] {
        let root = common::At::file();
        let store = root.store(StoreOptions::deterministic());
        let mut w = begin(&store, 4, chain);
        let run = w.id();
        push(&mut w, [0, 10, 20]);
        w.events.get_mut(&1).expect("rx").gap(Tick(100)).expect("gap");
        push(&mut w, [100, 110]);
        w.close(CloseAs::Closed).expect("close");
        store.set_current(run).expect("current");
        store.close().expect("close the store");

        let store = root.store(StoreOptions::deterministic());
        let gaps = store.project().state().runs.get(&run).map(|r| r.gaps.clone()).expect("the run");
        assert_eq!(gaps.get(&rx_id()), Some(&vec![span(25, 100)]), "{chain:?}");
        let mut w = store.reopen(run, crate::live::options(4, 0)).expect("reopen");
        let mut h = w.events(w.track_number(rx_id()).expect("rx")).expect("rx's handle");
        assert_eq!(h.gap(Tick(300)).expect("gap"), Some(span(115, 300)), "{chain:?}");
        h.push(Tick(300), Tick(305), 0, b"x").expect("push");
        drop(h);
        w.close(CloseAs::Closed).expect("close");
        let (got, holes) = starts(&store);
        assert_eq!(got, [0, 10, 20, 100, 110, 300], "{chain:?}");
        let gap = |s| Hole { layer: run, run, span: s, why: HoleWhy::Gap };
        assert_eq!(holes, [gap(span(25, 100)), gap(span(115, 300))], "{chain:?}");
    }
}
}

/// A store following the project file sees a gap once it reads the entry, while the run is written.
#[test]
fn a_follower_sees_a_gap_while_the_run_is_written() {
    let root = common::At::file();
    let store = root.store(StoreOptions::deterministic());
    let mut w = begin(&store, 5, EventsChain::Shared);
    let run = w.id();
    store.set_current(run).expect("current");
    push(&mut w, [0, 10]);
    w.events.get_mut(&1).expect("rx").gap(Tick(100)).expect("gap");
    push(&mut w, [100, 110]);
    w.seal_all().expect("seal");
    let r = Store::open_read(&common::project_path(root.path()), StoreOptions::deterministic(), Follow::OnRefresh).expect("open to read");
    r.refresh().expect("refresh");
    let cover = r.timeline().expect("timeline").coverage(rx_id(), span(0, 115)).expect("coverage");
    assert_eq!(
        cover,
        [
            Covered { span: span(0, 15), owner: Some(owner(run)) },
            Covered { span: span(15, 100), owner: None },
            Covered { span: span(100, 115), owner: Some(owner(run)) },
        ]
    );
    assert_eq!(starts(&r).1, [Hole { layer: run, run, span: span(15, 100), why: HoleWhy::Gap }]);
    drop(w);
}

/// A gap before any item says nothing.
#[test]
fn a_track_without_items_has_no_gap() {
    let root = common::At::file();
    let store = root.store(StoreOptions::deterministic());
    let mut w = begin(&store, 6, EventsChain::Shared);
    assert_eq!(w.events.get_mut(&1).expect("rx").gap(Tick(100)).expect("gap"), None);
    let run = w.id();
    w.close(CloseAs::Closed).expect("close");
    assert!(store.project().state().runs.get(&run).is_some_and(|r| r.gaps.is_empty()));
}
