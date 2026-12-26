//! A tile whose module hangs, fails, or draws what a click may set.

use core::sync::atomic::{AtomicU64, Ordering};
use core::time::Duration;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};

use eventfull_chart_api::{ChartInfoOwned, ChartModuleDyn, Deed, Offered, OfferedTable, Property, What, Why};
use eventfull_chart_draw::Origin;
use eventfull_chart_host::{Actions, Failure, LATE, Port, Rights, Source, State, Tile, WORK_MAX};
use eventfull_chart_module_trial::{Fault, Gated, faulty, honest};
use eventfull_table_host::RunError;

use crate::{ask, info};

/// A clock that a test moves.
#[derive(Clone, Default)]
struct Clock {
    millis: Arc<AtomicU64>,
    /// How far each look at it moves it.
    step: u64,
}

impl Clock {
    fn forward(&self, by: Duration) {
        self.millis.fetch_add(by.as_millis() as u64, Ordering::Relaxed);
    }
}

/// A module on `clock`, and what hears of each finished picture.
fn source(module: Arc<dyn ChartModuleDyn>, clock: &Clock) -> (Arc<Source>, Receiver<()>) {
    let (sender, woken) = channel();
    let sender = Mutex::new(sender);
    let clock = clock.clone();
    let port = Port {
        now: Box::new(move || Duration::from_millis(clock.millis.fetch_add(clock.step, Ordering::Relaxed))),
        // the test may be over by then
        wake: Box::new(move || _ = sender.lock().unwrap().send(())),
    };
    (Source::new(module, "Trial charts".to_owned(), port), woken)
}

/// The one tile of a module.
fn tile(module: Arc<dyn ChartModuleDyn>, info: &ChartInfoOwned, clock: &Clock) -> (Tile, Receiver<()>) {
    let (source, woken) = source(module, clock);
    (Tile::new(source, info.clone()), woken)
}

fn chart(id: &str) -> ChartInfoOwned {
    info(honest().charts(), id)
}

/// The mark of `row` in the first layer.
const fn mark(row: usize) -> Origin {
    Origin::Module { pane: 0, layer: 0, row }
}

const MAY_SET: Rights = Rights { charts: Actions::SetProperties, module: Actions::SetProperties };

/// What the app has at the click: the tables and properties of [ask], in another order.
const NOW: Offered<'static> = Offered {
    tables: &[OfferedTable {
        key: 0,
        rows: 240,
        columns: &[Some(eventfull_chart_module::tables::Stored::F64); 2],
    }],
    tracks: &[],
    properties: &[
        Property { key: 9, unit: "A", min: 0.0, max: 1.0 },
        Property { key: 2000, unit: "V", min: 0.0, max: 3.0 },
    ],
    // the tile's rights decide, not this
    may_set: true,
    grounds: &[],
};

#[test]
fn a_module_that_hangs_never_holds_the_tile() {
    let (gated, open, arrived) = Gated::new();
    let (clock, info) = (Clock::default(), chart("points"));
    let (tile, woken) = tile(Arc::new(gated), &info, &clock);
    assert!(matches!(tile.show().state, State::Idle));
    tile.ask(ask(&info, 500.0));
    arrived.recv().unwrap();
    assert!(matches!(tile.show().state, State::Waiting));
    open.send(()).unwrap();
    woken.recv().unwrap();
    let shown = tile.show();
    assert!(matches!(shown.state, State::Current), "{:?}", shown.state);
    let first = shown.picture.unwrap();

    // the module hangs: the calls below return, the picture stays, and after a while it is marked as old
    tile.ask(ask(&info, 510.0));
    arrived.recv().unwrap();
    assert!(matches!(tile.show().state, State::Waiting));
    clock.forward(LATE + Duration::from_millis(1));
    tile.ask(ask(&info, 520.0));
    let shown = tile.show();
    assert!(shown.state.is_old(), "{:?}", shown.state);
    assert!(Arc::ptr_eq(&first, shown.picture.as_ref().unwrap()));
    // the old picture still answers the pointer
    assert_eq!(tile.card(&first, mark(3), &NOW).unwrap().lines.len(), 1);
    let select = Deed::Select { table: 0, row: 3 };
    assert_eq!(tile.deed(&first, mark(3), &select, &NOW), Ok(select));
    assert_eq!(tile.deed(&first, mark(4), &select, &NOW), Err(Why::Unfit(What::Click)));
}

#[test]
fn of_the_asks_that_wait_only_the_newest_is_drawn() {
    let (gated, open, arrived) = Gated::new();
    let info = chart("points");
    let (tile, woken) = tile(Arc::new(gated), &info, &Clock::default());
    tile.ask(ask(&info, 510.0));
    arrived.recv().unwrap();
    for width in [520.0, 530.0, 540.0] {
        tile.ask(ask(&info, width));
    }
    open.send(()).unwrap();
    woken.recv().unwrap();
    assert_eq!(arrived.recv().unwrap().view.width, 540.0);
    assert!(matches!(tile.show().state, State::Waiting));
    open.send(()).unwrap();
    woken.recv().unwrap();
    assert!(matches!(tile.show().state, State::Current));
    assert!(arrived.try_recv().is_err());
}

#[test]
fn a_closed_tile_leaves_nothing_behind() {
    let (gated, open, arrived) = Gated::new();
    let info = chart("points");
    let (tile, _woken) = tile(Arc::new(gated), &info, &Clock::default());
    tile.ask(ask(&info, 500.0));
    arrived.recv().unwrap();
    tile.ask(ask(&info, 510.0));
    // it does not wait for the module
    drop(tile);
    open.send(()).unwrap();
    // no other call comes, and the module is gone with the thread
    assert!(arrived.recv().is_err());
}

#[test]
fn a_failure_keeps_the_last_good_picture() {
    let info = chart("points");
    let (tile, woken) = tile(Arc::new(honest()), &info, &Clock::default());
    tile.ask(ask(&info, 500.0));
    woken.recv().unwrap();
    let first = tile.show().picture.unwrap();
    tile.ask(ask(&chart("cells"), 500.0));
    woken.recv().unwrap();
    let shown = tile.show();
    assert!(
        matches!(&shown.state, State::Failed(why) if matches!(**why, Failure::Run(RunError::Request(_)))),
        "{:?}",
        shown.state
    );
    assert!(shown.state.is_old());
    assert!(Arc::ptr_eq(&first, &shown.picture.unwrap()));
    tile.ask(ask(&info, 510.0));
    woken.recv().unwrap();
    assert!(matches!(tile.show().state, State::Current));
}

#[test]
fn a_panic_in_the_app_ends_only_the_picture() {
    let info = info(faulty().charts(), &Fault::Panics.id());
    let (tile, woken) = tile(Arc::new(faulty()), &info, &Clock::default());
    for _ in 0..3 {
        tile.ask(ask(&info, 500.0));
        woken.recv().unwrap();
        let shown = tile.show();
        assert!(
            matches!(&shown.state, State::Failed(why) if matches!(**why, Failure::Panicked)),
            "{:?}",
            shown.state
        );
    }
}

/// What a module panics with may itself panic when it is dropped.
#[test]
fn a_panic_with_a_trap_leaves_the_tile_alive() {
    let info = info(faulty().charts(), &Fault::Trap.id());
    let (tile, woken) = tile(Arc::new(faulty()), &info, &Clock::default());
    for _ in 0..2 {
        tile.ask(ask(&info, 500.0));
        woken.recv().unwrap();
        assert!(matches!(tile.show().state, State::Failed(_)));
    }
}

#[test]
fn a_picture_that_takes_too_long_is_given_up() {
    let clock = Clock { step: WORK_MAX.as_millis() as u64 * 2 / 3, ..Clock::default() };
    let info = chart("points");
    let (tile, woken) = tile(Arc::new(honest()), &info, &clock);
    tile.ask(ask(&info, 500.0));
    woken.recv().unwrap();
    let shown = tile.show();
    assert!(
        matches!(&shown.state, State::Failed(why) if matches!(**why, Failure::TooLong { max: WORK_MAX })),
        "{:?}",
        shown.state
    );
}

const ONE_MISSING: [Rights; 3] = [
    Rights { charts: Actions::ReadOnly, module: Actions::ReadOnly },
    Rights { module: Actions::ReadOnly, ..MAY_SET },
    Rights { charts: Actions::ReadOnly, ..MAY_SET },
];

const SET: Deed = Deed::Set { property: 2000, value: 2.0 };

#[test]
fn a_click_sets_only_with_both_rights_on_the_newest_picture() {
    let info = chart("supply");
    let (mut tile, woken) = tile(Arc::new(honest()), &info, &Clock::default());
    // without a right the module is told of nothing to set, and has no click
    for rights in ONE_MISSING {
        tile.allow(rights);
        tile.ask(ask(&info, 500.0));
        woken.recv().unwrap();
        let picture = tile.show().picture.unwrap();
        tile.allow(MAY_SET);
        assert_eq!(tile.card(&picture, mark(1), &NOW).unwrap().click, Ok(None));
        assert!(tile.deed(&picture, mark(1), &SET, &NOW).is_err());
    }
    tile.ask(ask(&info, 510.0));
    woken.recv().unwrap();
    let picture = tile.show().picture.unwrap();
    assert_eq!(tile.card(&picture, mark(1), &NOW).unwrap().click, Ok(Some(SET)));
    assert_eq!(tile.deed(&picture, mark(1), &SET, &NOW), Ok(SET));
    // the card said another value; above what the property takes by now; a property that is gone
    assert_eq!(tile.deed(&picture, mark(0), &SET, &NOW), Err(Why::Unfit(What::Click)));
    assert!(tile.deed(&picture, mark(4), &Deed::Set { property: 2000, value: 5.0 }, &NOW).is_err());
    assert!(tile.deed(&picture, mark(1), &SET, &Offered { properties: &[], ..NOW }).is_err());
}

#[test]
fn a_right_taken_back_or_a_picture_gone_sets_nothing() {
    let info = chart("supply");
    let (mut tile, woken) = tile(Arc::new(honest()), &info, &Clock::default());
    tile.allow(MAY_SET);
    tile.ask(ask(&info, 510.0));
    woken.recv().unwrap();
    let picture = tile.show().picture.unwrap();
    // a right that is taken back holds for the picture that is there
    for rights in ONE_MISSING {
        tile.allow(rights);
        assert_eq!(tile.deed(&picture, mark(1), &SET, &NOW), Err(Why::NotAllowed(What::Click)));
    }
    tile.allow(MAY_SET);
    assert_eq!(tile.deed(&picture, mark(1), &SET, &NOW), Ok(SET));

    // a picture that is not shown any more sets nothing
    tile.ask(ask(&info, 520.0));
    woken.recv().unwrap();
    assert_eq!(tile.deed(&picture, mark(1), &SET, &NOW), Err(Why::NotAllowed(What::Click)));
    let newest = tile.show().picture.unwrap();
    assert_eq!(tile.deed(&newest, mark(1), &SET, &NOW), Ok(SET));
    // nor does one that is old
    tile.ask(ask(&chart("points"), 500.0));
    woken.recv().unwrap();
    assert!(tile.show().state.is_old());
    assert_eq!(tile.deed(&newest, mark(1), &SET, &NOW), Err(Why::NotAllowed(What::Click)));
}

/// What a person said yes to is asked again after the yes.
#[test]
fn a_yes_that_comes_late_holds_only_while_it_may() {
    let (mut tile, _woken) = tile(Arc::new(honest()), &chart("supply"), &Clock::default());
    for rights in ONE_MISSING {
        tile.allow(rights);
        assert_eq!(tile.still_may(&SET, &NOW), Err(Why::NotAllowed(What::Click)));
    }
    tile.allow(MAY_SET);
    assert_eq!(tile.still_may(&SET, &NOW), Ok(()));
    assert!(tile.still_may(&Deed::Set { property: 2000, value: 3.5 }, &NOW).is_err());
    assert!(tile.still_may(&Deed::Set { property: 2000, value: f64::NAN }, &NOW).is_err());
    assert!(tile.still_may(&SET, &Offered { properties: &[], ..NOW }).is_err());
}

#[test]
fn a_module_hears_of_properties_only_with_the_right() {
    let info = chart("supply");
    let without = ask(&info, 500.0);
    assert!(without.request().properties.is_empty() && without.keys().properties.is_empty());
    let with = without.allow(MAY_SET);
    assert_eq!(with.request().properties.len(), 1);
    assert_eq!(with.allow(Rights::default()).request().properties, []);
}

/// More tiles than a module may have jobs: each gets its picture, one after the other.
#[test]
fn many_tiles_of_a_module_take_turns() {
    let (gated, open, arrived) = Gated::new();
    let info = chart("points");
    let (source, woken) = source(Arc::new(gated), &Clock::default());
    let tiles: Vec<_> = (0..40).map(|_| Tile::new(Arc::clone(&source), info.clone())).collect();
    for (tile, width) in tiles.iter().zip(500_u16..) {
        tile.ask(ask(&info, f32::from(width)));
    }
    for (tile, width) in tiles.iter().zip(500_u16..) {
        assert_eq!(arrived.recv().unwrap().view.width, f32::from(width));
        assert!(arrived.try_recv().is_err(), "two calls at a time");
        open.send(()).unwrap();
        woken.recv().unwrap();
        assert!(matches!(tile.show().state, State::Current), "{:?}", tile.show().state);
    }
}
