//! What a signal is at a tick, and its jumps.

use eventfull_signal::{GapCause, LevelsBuf, MemorySignal};
use eventfull_signal_view::{Told, at_tick, neighbours};
use eventfull_time::{Tick, TickSpan, Ticks};

use crate::model::{axis, info, lay_out, levels, row, signal};

/// 1 from 100, 0 at 200, lost from 300 to 400, then 1, 0 at 500, told up to 600.
fn told() -> MemorySignal {
    let mut signal = MemorySignal::new(info(1)).expect("a signal");
    levels("1", |l| signal.start(Tick(100), l)).expect("a start");
    levels("0", |l| signal.change(Tick(200), l)).expect("a change");
    signal.lose(Tick(300), GapCause::Damaged).expect("a gap");
    levels("1", |l| signal.start(Tick(400), l)).expect("a start");
    levels("0", |l| signal.change(Tick(500), l)).expect("a change");
    signal.hold_to(Tick(600)).expect("in order");
    signal
}

#[test]
fn a_tick_is_told_settled_with_its_change_or_why_not() {
    let signal = told();
    let at = |tick| at_tick(&signal, Tick(tick), &mut LevelsBuf::default()).expect("it reads");
    assert_eq!(at(150), Told::Level { since: None, early: Ticks(0) });
    assert_eq!(at(200), Told::Level { since: Some(Tick(200)), early: Ticks(0) });
    let span = TickSpan::new(Tick(300), Tick(400)).expect("in order");
    assert_eq!(at(350), Told::Gap { span, cause: GapCause::Damaged });
    assert!(matches!(at(50), Told::Gap { cause: GapCause::NotStarted, .. }), "before the start");
    assert_eq!(at(600), Told::NotYet);
}

#[test]
fn jumps_stop_at_changes_and_the_ends_of_gaps() {
    let signal = told();
    let stops = |mut tick: i64, is_ahead: bool| {
        let mut stops = Vec::new();
        for _ in 0..20 {
            let next = neighbours(&signal, Tick(tick), Ticks(1)).expect("it reads");
            let Some(to) = (if is_ahead { next.after } else { next.before }) else {
                return stops;
            };
            stops.push(to.0);
            tick = to.0;
        }
        panic!("jumps go in circles: {stops:?}")
    };
    assert_eq!(stops(0, true), [100, 200, 300, 400, 500]);
    assert_eq!(stops(600, false), [500, 400, 300, 200, 100]);
    let far = neighbours(&signal, Tick(200), Ticks(150)).expect("it reads");
    assert_eq!((far.before, far.after), (None, Some(Tick(400))), "stops nearer than the gap are passed");
}

#[test]
fn a_lane_says_what_its_rows_are_at_the_cursor() {
    let mut rows = [
        row(signal("0", &[(50, "1"), (50, "Z")], 100)),
        row(signal("0000", &[(40, "1010")], 60)),
    ];
    let mut lane = lay_out(&mut rows, &axis(0, 100, 1_000.0));
    assert!(lane.cursor().is_none());
    lane.tell_cursor(Tick(50), 500.0, &mut rows);
    assert_eq!((lane.at_cursor(0), lane.at_cursor(1)), ("Z", "A"), "the settled level of the tick");
    lane.tell_cursor(Tick(70), 700.0, &mut rows);
    assert_eq!((lane.at_cursor(0), lane.at_cursor(1)), ("Z", ""), "the second is not told so far");
}
