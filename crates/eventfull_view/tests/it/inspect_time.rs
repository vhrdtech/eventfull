//! When a track's data is and by which clock (TL-346): the clock's maps with their error, a strip per layer, and the
//! holes with their kinds.

use std::sync::Arc;

use eventfull_core::TrackId;
use eventfull_samples::hosts;
use eventfull_samples::store::{PHASE_END, SampleStore};
use eventfull_store::{Catalogue, LaneTrack, Store, Tracks};
use eventfull_time::{Tick, TickSpan};
use eventfull_view::holes::HoleKind;
use eventfull_view::inspect::time::{MapFacts, TimeFacts};

const MS: i64 = 1_000_000;

fn tracks(store: &Store) -> Arc<Tracks> {
    let mut catalogue = Catalogue::new();
    catalogue.refresh(store, &[]).expect("the catalogue");
    catalogue.tracks().clone()
}

fn time(store: &Store, track: TrackId) -> TimeFacts {
    let timeline = store.timeline().expect("the timeline");
    TimeFacts::read(store, &timeline, (&tracks(store), LaneTrack::of(track))).expect("the track's time")
}

fn named(store: &Store, name: &str) -> TrackId {
    let tracks = tracks(store);
    let found = tracks.facts().find(|f| f.display == name);
    found.unwrap_or_else(|| panic!("no track {name}")).id
}

/// The one item of `items`.
fn only<T: std::fmt::Debug>(items: &[T]) -> &T {
    let [item] = items else { panic!("one item: {items:?}") };
    item
}

fn span(from: i64, to: i64) -> TickSpan {
    TickSpan::new(Tick(from), Tick(to)).expect("ordered")
}

#[test]
fn a_track_without_holes_says_its_clock_and_length() {
    let s = SampleStore::short(1).expect("samples");
    let t = time(&s.store, named(&s.store, "motor.phase"));
    assert_eq!(t.clock.name, "host");
    assert_eq!(t.clock.rate, "1 GHz");
    assert_eq!(t.clock.tick, "1 ns");
    assert_eq!(t.fact(), format!("{}, no gaps", t.length));
    let marks = &only(&t.strips).marks;
    assert_eq!(marks.len(), 1, "one stretch of data: {marks:?}");
    let ticks: Vec<Tick> = t.axis.iter().map(|(at, _)| *at).collect();
    assert!((2..=8).contains(&ticks.len()), "{:?} over {:?}", t.axis, t.span);
    assert!(ticks.is_sorted() && ticks.iter().all(|at| (0..=PHASE_END.0).contains(&at.0)), "{:?}", t.axis);
}

#[test]
fn mapped_clocks_say_their_error_drift_and_source() {
    let s = SampleStore::with_hosts(1).expect("samples");
    let [first, second] = hosts::LABELS;
    let map = |label: &str, to: &str| -> MapFacts {
        let t = time(&s.store, named(&s.store, label));
        let found = t.maps.iter().find(|m| m.to == to);
        found.unwrap_or_else(|| panic!("no map to {to}: {:?}", t.maps)).clone()
    };
    let exact = map(first, "host");
    assert_eq!((exact.error.as_str(), exact.drift.as_str()), ("exact", "none"));
    assert_eq!(exact.unmapped, None);
    assert!(exact.source.starts_with("run "), "{}", exact.source);
    let slow = map(second, "host");
    assert_eq!((slow.error.as_str(), slow.drift.as_str()), ("± 2 µs", "+50.000 ppm"));
    assert!(slow.start_at.is_some());
    let over = map(second, "pc-a");
    assert!(over.source.ends_with("; over host"), "{}", over.source);
}

#[test]
fn a_clock_nothing_maps_is_counted_not_listed() {
    let s = SampleStore::with_device_clock(1).expect("samples");
    let t = time(&s.store, named(&s.store, "dev0.events"));
    assert_eq!(t.maps, []);
    assert_eq!(t.maps_left, "3 other clocks of the project have no map to this one.");
    assert_eq!(t.trouble, Vec::<String>::new());
}

#[test]
fn a_newer_layer_is_on_top_and_takes_its_ticks_from_the_older() {
    let s = SampleStore::short(1).expect("samples");
    let track = named(&s.store, "motor.phase");
    let rerun = s.rerun_phase(4_000, 2_000).expect("a second run");
    let t = time(&s.store, track);
    let [top, under] = t.strips.as_slice() else {
        panic!("two layers: {:?}", t.strips)
    };
    assert_eq!((top.run, under.run), (rerun, s.run));
    let top: Vec<TickSpan> = top.marks.iter().map(|m| m.span).collect();
    assert_eq!(top, [span(400 * MS, 600 * MS)]);
    let under: Vec<TickSpan> = under.marks.iter().map(|m| m.span).collect();
    let [before, after] = under.as_slice() else {
        panic!("cut in two by the newer run: {under:?}")
    };
    assert_eq!((before.end(), after.start()), (Tick(400 * MS), Tick(600 * MS)));
    assert_eq!(t.fact(), format!("{}, no gaps", t.length));
}

#[test]
fn a_gap_is_marked_counted_and_listed() {
    let s = SampleStore::short(1).expect("samples");
    let ticks: Vec<i64> = (0..100).map(|k| k * 10 * MS).filter(|t| !(300 * MS..500 * MS).contains(t)).collect();
    let track = s.gapped("probe.gapped", &ticks, (300 * MS, 500 * MS)).expect("a gap");
    let t = time(&s.store, track);
    let counts: Vec<(HoleKind, usize, &str)> = t.counts.iter().map(|c| (c.kind, c.count, c.length.as_str())).collect();
    assert_eq!(counts, [(HoleKind::Gap, 1, "200 ms")]);
    let rows: Vec<(HoleKind, Tick, &str)> = t.holes.iter().map(|h| (h.kind, h.start, h.length.as_str())).collect();
    assert_eq!(rows, [(HoleKind::Gap, Tick(300 * MS), "200 ms")]);
    let marks = &only(&t.strips).marks;
    assert!(
        marks.iter().any(|m| m.hole == Some(HoleKind::Gap) && m.span == span(300 * MS, 500 * MS)),
        "{marks:?}"
    );
    assert!(t.fact().ends_with(", 1 gap"), "{}", t.fact());
}

#[test]
fn damage_shows_once_a_read_found_it() {
    let s = SampleStore::short(1).expect("samples");
    let ticks: Vec<i64> = (0..80).map(|k| k * 10 * MS).collect();
    let track = s.damaged("probe.damaged", &ticks, (16, 2)).expect("a damaged chunk");
    assert_eq!(time(&s.store, track).counts, [], "nothing read it yet");
    let read = s
        .store
        .timeline()
        .expect("the timeline")
        .track(track)
        .expect("the track")
        .items(None)
        .expect("read around it");
    assert_eq!(read.holes.len(), 1, "{:?}", read.holes);
    let t = time(&s.store, track);
    let hole = only(&t.holes);
    assert_eq!((hole.kind, hole.start), (HoleKind::Damaged, Tick(320 * MS)));
    let marks = &only(&t.strips).marks;
    assert!(marks.iter().any(|m| m.hole == Some(HoleKind::Damaged)), "{marks:?}");
}

#[test]
fn a_pruned_layer_is_a_hole_over_its_whole_reach() {
    let s = SampleStore::short(1).expect("samples");
    let track = named(&s.store, "motor.phase");
    s.store.prune_track(s.run, track).expect("pruned");
    let t = time(&s.store, track);
    let strip = only(&t.strips);
    assert!(strip.trouble.is_some());
    assert!(strip.marks.iter().all(|m| m.hole == Some(HoleKind::Pruned)), "{:?}", strip.marks);
    assert_eq!(t.counts.iter().map(|c| c.kind).collect::<Vec<_>>(), [HoleKind::Pruned]);
}

#[test]
fn a_run_being_written_ends_at_its_newest_item() {
    let s = SampleStore::short(1).expect("samples");
    let mut live = s.live_put("probe.live", 100 * MS).expect("a live run");
    live.push(8).expect("pushed");
    let track = named(&s.store, "probe.live");
    let t = time(&s.store, track);
    let whole = t.span.expect("it has items");
    assert_eq!(whole.start(), Tick(100 * MS));
    assert!(whole.end().0 < i64::MAX, "held to the items, not to the end of time");
    let strip = only(&t.strips);
    assert!(strip.live);
    assert!(strip.covers.starts_with("since "), "{}", strip.covers);
}
