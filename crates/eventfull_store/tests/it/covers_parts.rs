//! A run that covers separate parts of a range (`RunRecord::covers_parts`): current over its parts only, the ticks
//! between them left to the layers below or holes, read the same after the store opens again; a record whose parts
//! break their rules is refused at begin.

use eventfull_core::{ClockSpan, CoversPartsRefused, Ends, EventsDef, RunId, RunRecordOwned, TrackId};
use eventfull_store::{CloseAs, Covered, Hole, HoleWhy, Owner, RunRefused, Store, StoreError, StoreOptions, TrackState};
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

/// The record of `seed` covering `parts` of their hull on the host clock.
fn covering(seed: u64, parts: &[(i64, i64)]) -> RunRecordOwned {
    let parts: Vec<TickSpan> = parts.iter().map(|(a, b)| span(*a, *b)).collect();
    let hull = parts.iter().copied().reduce(TickSpan::hull);
    RunRecordOwned {
        covers: hull.map(|span| ClockSpan { clock: common::HOST, span }),
        covers_parts: parts,
        ..common::run_record(seed)
    }
}

/// A closed run of `record` with the rx track holding an item at each of `starts`, 5 ticks long.
fn write(store: &Store, record: &RunRecordOwned, starts: impl IntoIterator<Item = i64>) -> RunId {
    let mut w = W::new(store.begin_run(record, crate::live::options(4, 0)).expect("begin"));
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    w.add_events_track(&rx()).expect("track");
    for s in starts {
        w.push(1, Tick(s), Tick(s + 5), 0, &s.to_le_bytes()).expect("push");
    }
    let id = w.id();
    w.close(CloseAs::Closed).expect("close");
    id
}

fn owner(run: RunId) -> Owner {
    Owner { run, state: TrackState::Present }
}

fn read(store: &Store) -> (Vec<(i64, RunId)>, Vec<Hole>) {
    let read = store.timeline().expect("timeline").track(rx_id()).expect("track").items(None).expect("items");
    (read.items.iter().map(|i| (i.start, i.run())).collect(), read.holes)
}

crate::common::on_both! {
/// Put over its covered range above an older run, a run covering two parts owns them; the older run's items read
/// between them and past them.
fn a_layer_below_shows_between_the_parts(b) {
    let root = common::At::new(b);
    let store = root.store(StoreOptions::deterministic());
    let old = write(&store, &common::run_record(1), (0..10).map(|i| i * 10));
    store.set_current(old).expect("current");
    let new = write(&store, &covering(2, &[(0, 30), (60, 80)]), [5, 65]);
    let range = ClockSpan { clock: common::HOST, span: span(0, 80) };
    store.put(new, &[rx_id()], Some(range), eventfull_store::Aborted::Refuse).expect("a ranged put");

    let cover = store.timeline().expect("timeline").coverage(rx_id(), span(0, 100)).expect("coverage");
    assert_eq!(
        cover,
        [
            Covered { span: span(0, 30), owner: Some(owner(new)) },
            Covered { span: span(30, 60), owner: Some(owner(old)) },
            Covered { span: span(60, 80), owner: Some(owner(new)) },
            Covered { span: span(80, 95), owner: Some(owner(old)) },
            Covered { span: span(95, 100), owner: None },
        ]
    );
    let (items, holes) = read(&store);
    assert_eq!(holes, []);
    assert_eq!(items, [(5, new), (30, old), (40, old), (50, old), (65, new), (80, old), (90, old)]);
}
}

/// Alone, the run's ticks between its parts are holes, also after the store opens again and reads the record from the
/// file.
#[test]
fn the_ticks_between_the_parts_are_holes() {
    let root = common::At::file();
    let store = root.store(StoreOptions::deterministic());
    let run = write(&store, &covering(3, &[(0, 20), (50, 60), (90, 100)]), [0, 10, 50, 90]);
    store.set_current(run).expect("current");
    let gap = |a, b| Hole { layer: run, run, span: span(a, b), why: HoleWhy::Gap };
    let want = (vec![(0, run), (10, run), (50, run), (90, run)], vec![gap(20, 50), gap(60, 90)]);
    assert_eq!(read(&store), want);
    store.close().expect("close the store");

    let store = root.store(StoreOptions::deterministic());
    assert_eq!(read(&store), want, "read from the file");
    let cover = store.timeline().expect("timeline").coverage(rx_id(), span(15, 55)).expect("coverage");
    assert_eq!(
        cover,
        [
            Covered { span: span(15, 20), owner: Some(owner(run)) },
            Covered { span: span(20, 50), owner: None },
            Covered { span: span(50, 55), owner: Some(owner(run)) },
        ]
    );
}

/// Parts that aren't sorted and apart, or whose hull isn't what the run covers, are refused at begin.
#[test]
fn a_record_whose_parts_break_their_rules_is_refused() {
    let root = common::At::file();
    let store = root.store(StoreOptions::deterministic());
    let refused = |record: &RunRecordOwned| match store.begin_run(record, crate::live::options(4, 0)) {
        Err(StoreError::Runs(RunRefused::CoversParts(why))) => why,
        Err(e) => panic!("refused for another reason: {e}"),
        Ok(_) => panic!("begun"),
    };
    assert_eq!(refused(&covering(4, &[(0, 10), (10, 20)])), CoversPartsRefused::NotApart { index: 1 });
    assert_eq!(refused(&covering(4, &[(20, 30), (0, 10)])), CoversPartsRefused::NotApart { index: 1 });
    assert_eq!(refused(&covering(4, &[(0, 10), (15, 15), (20, 30)])), CoversPartsRefused::Instant { index: 1 });
    let wider = RunRecordOwned {
        covers: Some(ClockSpan { clock: common::HOST, span: span(0, 40) }),
        ..covering(4, &[(0, 10), (20, 30)])
    };
    assert_eq!(refused(&wider), CoversPartsRefused::NotHull);
    let none = RunRecordOwned { covers: None, ..covering(4, &[(0, 10)]) };
    assert_eq!(refused(&none), CoversPartsRefused::NoCovers);
    store
        .begin_run(&covering(4, &[(0, 10)]), crate::live::options(4, 0))
        .expect("one part: its covered range");
}
