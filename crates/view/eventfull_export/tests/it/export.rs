//! The sample project written in each form, against its golden file.

use std::path::Path;

use eventfull_core::{AnchorOwned, ItemRef, OnOwned, Place, ThreadState, Tick};
use eventfull_export::{Export, ExportError, csv, json, markdown};
use eventfull_store::{Openness, Store, ThreadFilter};
use eventfull_time::ClockOrigin;
use eventfull_view::decode::Decoders;

use crate::sample::{self, ANA, BO, DEV, HOST, post, span};

/// Threads on a time, on items and the track of a run, on the whole project and on a clock without a map.
fn project() -> (tempfile::TempDir, Store) {
    let (dir, store) = sample::store();
    let (run, track) = sample::run(&store);
    let anchor = |place, on| AnchorOwned { clock: HOST, place, on, run: None };
    let time = anchor(Place::At(Tick(1_500_000_000)), OnOwned::Time);
    let a = post(&store, ANA, vec![time], None, "Clipped here?\nThe **scope** says so.", &["rf", "a;b"], None);
    let first = ItemRef { run, track, ordinal: 1 };
    let anchors = vec![
        anchor(
            Place::Span(span(1_000_000_000, 2_000_000_000)),
            OnOwned::Items { first, count: 2, field: String::new() },
        ),
        anchor(Place::Span(span(0, 3_000_000_000)), OnOwned::Track(track)),
    ];
    let b = post(&store, BO, anchors, None, "=late frame", &["can"], None);
    post(&store, BO, Vec::new(), Some(a), "yes, at 1.5 s", &[], None);
    post(&store, ANA, Vec::new(), Some(b), "fixed, see \"v2\"", &[], Some(ThreadState::Resolved));
    post(&store, ANA, Vec::new(), None, "# Plan for the next capture", &[], None);
    let lost = AnchorOwned {
        clock: DEV,
        place: Place::At(Tick(5)),
        on: OnOwned::Time,
        run: None,
    };
    post(&store, BO, vec![lost], None, "device side", &[], None);
    (dir, store)
}

fn golden(name: &str, got: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden").join(name);
    if std::env::var_os("UPDATE_SNAPSHOTS").is_some() {
        std::fs::write(&path, got).expect("written");
    }
    let want = std::fs::read_to_string(&path).expect("the golden file");
    assert_eq!(got, want, "{name}");
}

#[test]
fn markdown_matches_its_golden_file() {
    let (_dir, store) = project();
    let view = sample::view(&store, ThreadFilter::default());
    let clock = sample::host_clock();
    let export = Export { view: &view, clock: &clock };
    golden("notes.md", &markdown(&export, &store, &Decoders::default()).expect("exported"));
}

#[test]
fn csv_matches_its_golden_file() {
    let (_dir, store) = project();
    golden("notes.csv", &sample::csv_of(&store, ThreadFilter::default()));
}

#[test]
fn json_matches_its_golden_file() {
    let (_dir, store) = project();
    let view = sample::view(&store, ThreadFilter::default());
    let clock = sample::host_clock();
    golden("notes.json", &json(&Export { view: &view, clock: &clock }).expect("exported"));
}

/// The view's filter is the export's: open threads of one tag export alone.
#[test]
fn an_export_takes_the_views_filter() {
    let (_dir, store) = project();
    let open_rf = ThreadFilter {
        state: Some(Openness::Open),
        tag: Some("rf".into()),
        ..ThreadFilter::default()
    };
    let out = sample::csv_of(&store, open_rf);
    assert!(out.contains("Clipped here?") && out.contains("yes, at 1.5 s"), "{out}");
    assert!(!out.contains("late frame") && !out.contains("device side"), "{out}");
}

/// A clock counted from the Unix epoch reads as UTC dates.
#[test]
fn a_wall_clock_reads_as_dates() {
    let (_dir, store) = sample::store();
    let at = AnchorOwned {
        clock: HOST,
        place: Place::At(Tick(1_763_200_000_250_000_000)),
        on: OnOwned::Time,
        run: None,
    };
    post(&store, ANA, vec![at], None, "then", &[], None);
    let view = sample::view(&store, ThreadFilter::default());
    let clock = sample::clock(ClockOrigin::UnixEpoch);
    let out = markdown(&Export { view: &view, clock: &clock }, &store, &Decoders::default()).expect("exported");
    assert!(out.contains("  - time at 2025-11-15T09:46:40.25Z"), "{out}");
}

#[test]
fn another_clock_than_the_views_is_refused() {
    let (_dir, store) = project();
    let view = sample::view(&store, ThreadFilter::default());
    let other = eventfull_time::Clock::with_tick_resolution(
        DEV,
        ClockOrigin::Boot,
        eventfull_time::Rate::new(exact_units::Magnitude::pow10(6)),
        "dev".into(),
    )
    .expect("a clock");
    let export = Export { view: &view, clock: &other };
    for refused in [csv(&export), json(&export), markdown(&export, &store, &Decoders::default())] {
        assert!(matches!(refused, Err(ExportError::OtherClock { view: HOST, clock: DEV })), "{refused:?}");
    }
}
