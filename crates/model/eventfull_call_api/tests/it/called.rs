use eventfull_call_api::{CALLED_MAX, CalledFault, CalledOwned, ClickedOwned, SPANS_MAX, VERSION};
use eventfull_module_api::{ColumnOwned, Element, FitsOwned, GROUPS_MAX, GroupValueOwned, INITIAL_MAX, NAME_MAX};
use eventfull_table_api::COLUMNS_MAX;
use eventfull_time::{Clock, ClockDefOwned, ClockKey, ClockOrigin, Rate, Tick, TickSpan};
use exact_units::Magnitude;
use shrink_wrap::prelude::*;

use crate::{item, longest};

fn called(clicked: ClickedOwned) -> CalledOwned {
    CalledOwned { name: "reset".into(), clicked, settings: vec![] }
}

fn clock() -> ClockDefOwned {
    let rate = Rate::new(Magnitude::ONE);
    let clock = Clock::with_tick_resolution(ClockKey(7), ClockOrigin::UnixEpoch, rate, String::new()).expect("a clock");
    ClockDefOwned::try_from(&clock).expect("it counts time")
}

fn selection(spans: usize) -> ClickedOwned {
    let span = TickSpan::new(Tick(i64::MIN), Tick(i64::MAX)).expect("a span");
    ClickedOwned::Selection {
        track: FitsOwned::Events { types: vec![item("can::Frame")] },
        clock: clock(),
        spans: vec![span; spans],
    }
}

fn table(columns: usize, name: &str) -> ClickedOwned {
    let column = ColumnOwned { name: name.into(), unit: name.into() };
    ClickedOwned::Table { columns: vec![column; columns], rows: Some(u64::MAX) }
}

fn settings(groups: usize, len: usize) -> Vec<GroupValueOwned> {
    let group = |n| GroupValueOwned { group: format!("tech.vhrd.g{n}"), value: vec![7; len] };
    (0..groups).map(group).collect()
}

fn checked(clicked: ClickedOwned) -> Result<(), CalledFault> {
    called(clicked).check()
}

#[test]
fn everything_that_can_be_clicked_reads_back() {
    let clicked = [
        ClickedOwned::Nothing,
        ClickedOwned::Lane { track: FitsOwned::Series { elements: vec![Element::F32] } },
        ClickedOwned::Lane { track: FitsOwned::Events { types: vec![] } },
        selection(2),
        table(3, "load current"),
        ClickedOwned::Table { columns: vec![], rows: None },
        ClickedOwned::Device { api: "radio_api".into(), wire: VERSION },
    ];
    for clicked in clicked {
        let call = CalledOwned { settings: settings(1, 3), ..called(clicked) };
        assert_eq!(call.check(), Ok(()));
        let bytes = call.to_ww_bytes_owned().expect("writes");
        assert_eq!(CalledOwned::from_ww_bytes_owned(&bytes), Ok(call));
    }
}

#[test]
fn a_click_of_a_newer_kind_reads_and_is_refused() {
    let bytes = called(ClickedOwned::Newer(77)).to_ww_bytes_owned().expect("writes");
    let read = CalledOwned::from_ww_bytes_owned(&bytes).expect("reads");
    assert_eq!(read.check(), Err(CalledFault::Newer));
}

#[test]
fn a_track_is_told_by_one_kind() {
    let lane = |track| checked(ClickedOwned::Lane { track });
    let two = FitsOwned::Events { types: vec![item("A"), item("B")] };
    assert_eq!(lane(two), Err(CalledFault::Track));
    let two = FitsOwned::Series { elements: vec![Element::I8, Element::I16] };
    assert_eq!(lane(two), Err(CalledFault::Track));
    let newer = FitsOwned::Series { elements: vec![Element::Newer(77)] };
    assert_eq!(lane(newer), Err(CalledFault::Track));
    assert_eq!(lane(FitsOwned::Newer(77)), Err(CalledFault::Track));
}

#[test]
fn each_part_of_a_call_has_its_limit() {
    assert_eq!(checked(selection(SPANS_MAX)), Ok(()));
    assert_eq!(checked(selection(SPANS_MAX + 1)), Err(CalledFault::Spans { has: SPANS_MAX + 1 }));
    // the longest names of all columns are 2 MiB
    assert_eq!(checked(table(COLUMNS_MAX, &longest())), Ok(()));
    assert_eq!(checked(table(COLUMNS_MAX + 1, "a")), Err(CalledFault::Columns { has: COLUMNS_MAX + 1 }));
    assert_eq!(checked(table(1, &"n".repeat(NAME_MAX + 1))), Err(CalledFault::ColumnName { column: 0 }));
    let with = |settings| CalledOwned { settings, ..called(ClickedOwned::Nothing) }.check();
    assert_eq!(with(settings(GROUPS_MAX, 1)), Ok(()));
    assert_eq!(with(settings(GROUPS_MAX + 1, 1)), Err(CalledFault::Settings));
    assert_eq!(with(settings(1, INITIAL_MAX)), Ok(()));
    assert_eq!(with(settings(1, INITIAL_MAX + 1)), Err(CalledFault::Settings));
}

/// Each part may be within its limit, and all together more than a message.
#[test]
fn the_whole_of_a_call_has_a_limit() {
    let settings = settings(GROUPS_MAX, INITIAL_MAX);
    let call = CalledOwned { settings, ..called(ClickedOwned::Nothing) };
    let len = call.to_ww_bytes_owned().expect("writes").len();
    assert!(len > CALLED_MAX, "{len}");
    assert_eq!(call.check(), Err(CalledFault::TooLong { len }));
}
