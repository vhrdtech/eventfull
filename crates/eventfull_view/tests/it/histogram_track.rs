//! A histogram's values read from an events track (AX-2): the numbers a typed item carries, durations and gaps, read
//! in batches, and the items of a range of values as a highlight a linked view takes.

use eventfull_core::{Burst, RunId, TrackId};
use eventfull_samples::{Item, events_run, ns_clock};
use eventfull_time::Tick;
use eventfull_view::decode::{BURST_ENERGY_UNIT, Decoders, NumberField, TrackDecoder};
use eventfull_view::histogram::{Quantity, Range, TrackValues};
use eventfull_view::{Highlight, ViewContext};
use exact_units::Fixed;
use shrink_wrap::SerializeShrinkWrapOwned as _;
use ww_tape::ItemsOwned;

use crate::view;

const RUN: RunId = RunId { record: [3; 16], nonce: 1 };
const TRACK: TrackId = TrackId(5);

fn burst_decoder() -> TrackDecoder {
    Decoders::default().for_track(&ItemsOwned::ShrinkWrap(eventfull_core::type_ref_owned(eventfull_core::BURST_PATH)))
}

fn burst(energy: f32) -> Vec<u8> {
    let b = Burst {
        peak: Fixed::try_new(0.5).expect("fits"),
        rise: Fixed::try_new(0.001).expect("fits"),
        energy: Fixed::try_new(energy).expect("fits"),
        centroid: Fixed::try_new(1200.0).expect("fits"),
        ratio: Fixed::try_new(8.0).expect("fits"),
        cut: false,
    };
    b.to_ww_bytes_owned().expect("encodes")
}

/// Items at 1 ms apart, the `k`th lasting `k` microseconds with energy `k`.
fn bursts(n: i64) -> Vec<Item> {
    (0..n)
        .map(|k| Item {
            start: Tick(k * 1_000_000),
            end: Tick(k * 1_000_000 + k * 1_000),
            flags: 0,
            payload: burst(k as f32),
        })
        .collect()
}

#[test]
fn a_typed_item_lists_its_numbers_with_units() {
    let d = burst_decoder();
    let bytes = burst(2.5);
    let numbers = d.numbers(&bytes, 0);
    let paths: Vec<&str> = numbers.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["peak", "rise", "energy", "centroid", "ratio"], "every number, not the flag");
    assert_eq!(d.kind(), eventfull_view::decode::DecoderKind::Registered, "registered by default");
    let rise = numbers.iter().find(|f| f.path == "rise").expect("rise");
    assert_eq!(rise.symbol, "s");
    assert_eq!(numbers.iter().find(|f| f.path == "centroid").map(|f| f.symbol.as_str()), Some("Hz"));
    assert_eq!(d.number(&bytes, 0, "energy"), Some(2.5));
    let mut cells = eventfull_view::decode::Cells::default();
    d.cells(&bytes, 0, &mut cells);
    let named: Vec<(&str, &str)> = cells.iter().map(|c| (c.name, c.unit)).collect();
    let listed: Vec<(&str, &str)> = numbers.iter().map(|f| (f.path.as_str(), f.symbol.as_str())).collect();
    assert_eq!(
        named.get(..listed.len()),
        Some(listed.as_slice()),
        "the table's cells and the histogram's numbers agree"
    );
    assert_eq!(d.number(&bytes, 0, "cut"), None, "a flag is not a number");
    assert_eq!(d.number(&bytes, 0, "nowhere"), None);
    assert_eq!(d.number(&bytes, 0, "energy.deeper"), None);
}

#[test]
fn raw_bytes_carry_no_numbers() {
    let d = Decoders::default().for_track(&ItemsOwned::RawBytes);
    assert_eq!(d.numbers(b"12", 0), Vec::<NumberField>::new());
    assert_eq!(d.number(b"12", 0, ""), None);
}

#[test]
fn a_field_is_read_in_batches_to_the_end() {
    let run = events_run(ns_clock().expect("clock"), "bursts", bursts(1000)).expect("run");
    let reads = run.reads().expect("reads");
    let energy = Quantity::Field(NumberField::with_unit("energy", BURST_ENERGY_UNIT));
    let mut v = TrackValues::new((RUN, TRACK), energy, burst_decoder(), run.clock());
    let mut calls = 0;
    while !v.catch_up(&reads, 300).expect("reads") {
        calls += 1;
        assert!(v.read_to() <= 300 * calls, "at most 300 items a call");
    }
    assert_eq!(calls, 3);
    assert_eq!(v.distribution().len(), 1000);
    let expected: Vec<f64> = (0..1000).map(f64::from).collect();
    assert_eq!(v.distribution().values(), expected.as_slice());
    assert!(v.catch_up(&reads, 300).expect("reads"), "nothing more");
    assert_eq!(v.distribution().len(), 1000, "nothing read twice");
}

#[test]
fn durations_and_gaps_are_in_seconds() {
    let run = events_run(ns_clock().expect("clock"), "bursts", bursts(500)).expect("run");
    let reads = run.reads().expect("reads");
    let mut durations = TrackValues::new((RUN, TRACK), Quantity::Duration, burst_decoder(), run.clock());
    let mut gaps = TrackValues::new((RUN, TRACK), Quantity::Gap, burst_decoder(), run.clock());
    // batches that split decoded groups, so a gap crosses a call
    while !durations.catch_up(&reads, 77).expect("reads") {}
    while !gaps.catch_up(&reads, 77).expect("reads") {}
    let d = durations.distribution();
    assert_eq!(d.len(), 500);
    for (k, &v) in d.values().iter().enumerate() {
        assert!((v - k as f64 * 1e-6).abs() < 1e-15, "duration {k}: {v}");
    }
    let g = gaps.distribution();
    assert_eq!(g.len(), 499, "the first item has no gap");
    assert!(g.values().iter().all(|&v| (v - 1e-3).abs() < 1e-15), "1 ms apart");
    assert_eq!(Quantity::Gap.unit().symbol(), "s");
}

#[test]
fn a_range_of_values_highlights_its_items_in_a_linked_view() {
    let run = events_run(ns_clock().expect("clock"), "bursts", bursts(200)).expect("run");
    let reads = run.reads().expect("reads");
    let mut v = TrackValues::new((RUN, TRACK), Quantity::Field(NumberField::plain("energy")), burst_decoder(), run.clock());
    while !v.catch_up(&reads, 1000).expect("reads") {}
    let h = v.highlight(Range::new(10.0, 19.5).expect("range"));
    assert_eq!((h.run, h.track), (RUN, TRACK));
    assert_eq!(h.ordinals(), (10..20).collect::<Vec<u64>>().as_slice());
    assert!(h.holds_any(&(15..16)));
    assert!(h.holds_any(&(0..11)));
    assert!(!h.holds_any(&(0..10)));
    assert!(!h.holds_any(&(20..200)));

    let ctx = ViewContext::new(eventfull_time::ClockKey(1));
    let mut timeline = view(0.0, 1.0);
    timeline.link(&ctx).expect("same clock");
    let mut histogram = eventfull_view::ViewLink::new(&ctx);
    histogram.push(|s| s.highlight = Some(h.clone()));
    assert!(timeline.sync(), "the timeline takes the change");
    assert_eq!(timeline.highlight(), Some(&h));
    histogram.push(|s| s.highlight = None);
    assert!(timeline.sync());
    assert_eq!(timeline.highlight(), None);
}

#[test]
fn a_highlight_holds_its_ordinals_sorted_once() {
    let h = Highlight::new((RUN, TRACK), vec![9, 3, 3, 7]);
    assert_eq!(h.ordinals(), [3, 7, 9]);
}
