//! A tile whose module hangs, fails, or draws what a click may set.

use core::sync::atomic::{AtomicU64, Ordering};
use core::time::Duration;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};

use eventfull_chart_api::{ChartInfoOwned, ChartModuleDyn, Deed, Offered, OfferedTable, Property, Why};
use eventfull_chart_draw::Origin;
use eventfull_chart_host::{Actions, Failure, LATE, Maker, Port, Rights, State, Tile, WORK_MAX};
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

/// A tile on `clock`, and what hears of each finished picture.
fn tile(module: Arc<dyn ChartModuleDyn>, info: &ChartInfoOwned, clock: &Clock) -> (Tile, Receiver<()>) {
    let (sender, woken) = channel();
    let sender = Mutex::new(sender);
    let clock = clock.clone();
    let port = Port {
        now: Arc::new(move || Duration::from_millis(clock.millis.fetch_add(clock.step, Ordering::Relaxed))),
        // the test may be over by then
        wake: Arc::new(move || drop(sender.lock().unwrap().send(()))),
    };
    (Tile::new(Maker { module, info: info.clone(), name: "Trial charts".to_owned() }, port), woken)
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
    for width in [520.0, 530.0, 540.0] {
        tile.ask(ask(&info, width));
    }
    let shown = tile.show();
    assert!(shown.state.is_old(), "{:?}", shown.state);
    assert!(Arc::ptr_eq(&first, shown.picture.as_ref().unwrap()));
    // the old picture still answers the pointer
    assert_eq!(tile.card(&first, mark(3), &NOW).unwrap().lines.len(), 1);
    assert_eq!(tile.deed(&first, mark(3), &NOW), Ok(Some(Deed::Select { table: 0, row: 3 })));

    // of the asks meanwhile only the newest is drawn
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

#[test]
fn a_click_sets_only_with_both_rights_on_the_newest_picture() {
    let info = chart("supply");
    let (mut tile, woken) = tile(Arc::new(honest()), &info, &Clock::default());
    let set = Ok(Some(Deed::Set { property: 2000, value: 2.0 }));
    // the module is told of no right, and has no click
    for rights in [
        Rights::default(),
        Rights { module: Actions::ReadOnly, ..MAY_SET },
        Rights { charts: Actions::ReadOnly, ..MAY_SET },
    ] {
        tile.allow(rights);
        tile.ask(ask(&info, 500.0));
        woken.recv().unwrap();
        let picture = tile.show().picture.unwrap();
        assert_eq!(tile.deed(&picture, mark(1), &NOW), Ok(None));
        tile.allow(MAY_SET);
        assert_eq!(tile.deed(&picture, mark(1), &NOW), Ok(None));
    }
    tile.ask(ask(&info, 510.0));
    woken.recv().unwrap();
    let picture = tile.show().picture.unwrap();
    assert_eq!(tile.deed(&picture, mark(1), &NOW), set);
    // above what the property takes by now, and a property that is gone
    assert!(tile.deed(&picture, mark(4), &NOW).is_err());
    assert!(tile.deed(&picture, mark(1), &Offered { properties: &[], ..NOW }).is_err());

    // a right that is taken back holds for the picture that is there
    for rights in [
        Rights::default(),
        Rights { module: Actions::ReadOnly, ..MAY_SET },
        Rights { charts: Actions::ReadOnly, ..MAY_SET },
    ] {
        tile.allow(rights);
        assert!(matches!(tile.deed(&picture, mark(1), &NOW), Err(Why::NotAllowed(_))));
    }
    tile.allow(MAY_SET);
    assert_eq!(tile.deed(&picture, mark(1), &NOW), set);

    // a picture that is not shown any more sets nothing
    tile.ask(ask(&info, 520.0));
    woken.recv().unwrap();
    assert!(matches!(tile.deed(&picture, mark(1), &NOW), Err(Why::NotAllowed(_))));
    let newest = tile.show().picture.unwrap();
    assert_eq!(tile.deed(&newest, mark(1), &NOW), set);
    // nor does one that is old
    tile.ask(ask(&chart("points"), 500.0));
    woken.recv().unwrap();
    assert!(tile.show().state.is_old());
    assert!(matches!(tile.deed(&newest, mark(1), &NOW), Err(Why::NotAllowed(_))));
}
