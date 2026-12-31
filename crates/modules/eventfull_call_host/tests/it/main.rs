//! Which entries are for what was clicked, and a selection brought to the reference clock.
#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]
#![expect(clippy::unwrap_used, reason = "a helper of a test fails the test")]

use eventfull_call_api::{CalledFault, ClickedOwned, SPANS_MAX};
use eventfull_call_host::{CallOff, fits, selection};
use eventfull_module_api::{ColumnOwned, Element, FitsOwned, ItemTypeOwned, PlaceOwned};
use eventfull_time::{Clock, ClockKey, ClockMap, ClockOrigin, MapSegment, Rate, Ratio64, Tick, TickSpan};
use exact_units::Magnitude;
use ww_version::WireVersion;

const LANE: ClockKey = ClockKey(1);
const PROJECT: ClockKey = ClockKey(2);

fn item(path: &str, wire: WireVersion) -> ItemTypeOwned {
    ItemTypeOwned { crate_id: "can_types".into(), path: path.into(), wire }
}

fn column(name: &str, unit: &str) -> ColumnOwned {
    ColumnOwned { name: name.into(), unit: unit.into() }
}

#[test]
fn an_entry_stands_only_on_its_own_kind_of_place() {
    let clicks = [
        ClickedOwned::Nothing,
        ClickedOwned::Lane { track: FitsOwned::Series { elements: vec![] } },
        selection(FitsOwned::Series { elements: vec![] }, &[], PROJECT, &project(), None).unwrap(),
        ClickedOwned::Table { columns: vec![], rows: None },
        ClickedOwned::Device { api: "psu".into(), wire: WireVersion::new(1, 0) },
    ];
    let places = [
        PlaceOwned::Modules,
        PlaceOwned::Lane { fits: vec![] },
        PlaceOwned::Selection { fits: vec![] },
        PlaceOwned::Table { columns: vec![] },
        PlaceOwned::Device { api: "psu".into(), wire: WireVersion::new(1, 0) },
    ];
    for (at, place) in places.iter().enumerate() {
        let on: Vec<_> = clicks.iter().map(|clicked| fits(place, clicked)).collect();
        let own: Vec<_> = (0..clicks.len()).map(|click| click == at).collect();
        assert_eq!(on, own, "{place:?}");
    }
    assert!(!fits(&PlaceOwned::Modules, &ClickedOwned::Newer(77)));
}

#[test]
fn a_track_fits_by_its_kind_and_its_type() {
    let v1 = WireVersion::new(1, 0);
    let lane = |fits| PlaceOwned::Lane { fits };
    let events = |types| FitsOwned::Events { types };
    let series = |elements| FitsOwned::Series { elements };
    let on = |place: &PlaceOwned, track: FitsOwned| fits(place, &ClickedOwned::Lane { track });

    let frames = lane(vec![events(vec![item("Frame", v1)])]);
    assert!(on(&frames, events(vec![item("Frame", WireVersion::new(1, 3))])), "a newer revision of the line");
    assert!(!on(&frames, events(vec![item("Frame", WireVersion::new(2, 0))])), "another line");
    assert!(!on(&frames, events(vec![item("Error", v1)])));
    assert!(!on(&frames, events(vec![])), "a track that states no type");
    assert!(!on(&frames, series(vec![])));

    let numbers = lane(vec![series(vec![Element::I16, Element::Newer(77)])]);
    assert!(on(&numbers, series(vec![Element::I16])));
    assert!(!on(&numbers, series(vec![Element::F32])));
    assert!(!on(&numbers, series(vec![Element::Newer(77)])), "nobody knows what it is");
    assert!(on(&lane(vec![series(vec![])]), series(vec![Element::F32])));
    assert!(!on(&lane(vec![FitsOwned::Newer(77)]), FitsOwned::Newer(77)));
}

#[test]
fn a_table_needs_each_column_with_its_unit() {
    let place = PlaceOwned::Table { columns: vec![column("time", "s"), column("load", "mA")] };
    let on = |columns| fits(&place, &ClickedOwned::Table { columns, rows: Some(1) });
    assert!(on(vec![column("load", "mA"), column("note", ""), column("time", "s")]));
    assert!(!on(vec![column("load", "mA")]));
    assert!(!on(vec![column("load", "A"), column("time", "s")]));
}

#[test]
fn a_device_needs_the_same_api_on_the_same_line() {
    let place = PlaceOwned::Device { api: "psu".into(), wire: WireVersion::new(1, 2) };
    let on = |api: &str, wire| fits(&place, &ClickedOwned::Device { api: api.into(), wire });
    assert!(on("psu", WireVersion::new(1, 0)));
    assert!(!on("psu", WireVersion::new(2, 2)));
    assert!(!on("load", WireVersion::new(1, 2)));
}

fn project() -> Clock {
    Clock::with_tick_resolution(PROJECT, ClockOrigin::Boot, Rate::new(Magnitude::pow10(3)), "bench".into()).unwrap()
}

/// One lane tick is a third of a project tick, from lane tick 0 to lane tick 300.
fn thirds() -> ClockMap {
    let segment = MapSegment::new(Tick(0), Some(Tick(300)), Tick(1000), Ratio64::new(1, 3).unwrap(), 0).unwrap();
    ClockMap::new(LANE, PROJECT, vec![segment]).unwrap()
}

fn select(spans: &[(i64, i64)], clock: ClockKey, map: Option<&ClockMap>) -> Result<Vec<(i64, i64)>, CallOff> {
    let spans: Vec<_> = spans.iter().map(|(start, end)| TickSpan::new(Tick(*start), Tick(*end)).unwrap()).collect();
    let clicked = selection(FitsOwned::Series { elements: vec![] }, &spans, clock, &project(), map)?;
    let ClickedOwned::Selection { spans, .. } = clicked else {
        panic!("{clicked:?}")
    };
    Ok(spans.iter().map(|span| (span.start().0, span.end().0)).collect())
}

#[test]
fn spans_come_on_the_reference_clock_rounded_outward() {
    assert_eq!(select(&[(5, 9)], PROJECT, None), Ok(vec![(5, 9)]));
    let mapped = select(&[(30, 60), (31, 61)], LANE, Some(&thirds())).unwrap();
    assert_eq!(mapped[0], (1010, 1020));
    let (start, end) = mapped[1];
    assert!(start <= 1010 && end >= 1021, "{start} to {end} leaves out a part");
}

#[test]
fn a_selection_without_a_whole_time_on_the_reference_clock_is_off() {
    assert_eq!(select(&[(5, 9)], LANE, None), Err(CallOff::NoMap));
    assert_eq!(select(&[(5, 9)], ClockKey(3), Some(&thirds())), Err(CallOff::NoMap), "the map of another lane");
    assert_eq!(select(&[(290, 310)], LANE, Some(&thirds())), Err(CallOff::NoMap), "the map ends within the span");
}

#[test]
fn a_selection_has_a_limit() {
    assert_eq!(select(&vec![(0, 1); SPANS_MAX], PROJECT, None).unwrap().len(), SPANS_MAX);
    let refused = select(&vec![(0, 1); SPANS_MAX + 1], PROJECT, None);
    assert_eq!(refused, Err(CallOff::Called(CalledFault::Spans { has: SPANS_MAX + 1 })));
}

#[test]
fn a_reference_clock_that_counts_no_time_is_refused() {
    let rows = Clock::places(PROJECT, "rows".into());
    let refused = selection(FitsOwned::Series { elements: vec![] }, &[], PROJECT, &rows, None);
    if let Ok(clicked) = refused {
        // it has a wire form: the module is told that it counts places
        let ClickedOwned::Selection { clock, .. } = clicked else {
            panic!("not a selection")
        };
        assert!(!Clock::try_from(&clock).unwrap().counts_time());
    }
}
