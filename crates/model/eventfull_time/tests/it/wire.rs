//! The wire forms (feature `shrink_wrap`): every type round-trips, and what the constructors refuse doesn't decode.

use eventfull_time::*;
use exact_units::Magnitude;
use shrink_wrap::prelude::*;

fn rt<T: SerializeShrinkWrapOwned + DeserializeShrinkWrapOwned + PartialEq + core::fmt::Debug>(value: &T) -> Vec<u8> {
    let bytes = value.to_ww_bytes_owned().expect("encodes");
    assert_eq!(&T::from_ww_bytes_owned(&bytes).expect("decodes"), value);
    bytes
}

fn slope() -> Ratio64 {
    Ratio64::new(50_000, 3).expect("positive")
}

fn segment(a0: i64, a1: Option<i64>, b0: i64) -> MapSegment {
    MapSegment::new(Tick(a0), a1.map(Tick), Tick(b0), slope(), 12).expect("not empty")
}

fn clock() -> Clock {
    Clock::new(
        ClockKey(1),
        ClockOrigin::Boot,
        Rate::new(Magnitude::pow10(9)),
        Resolution::new(Magnitude::pow10(-9)),
        "host".into(),
    )
    .expect("valid clock")
}

/// The same fields as a span or a segment, without the rules, to write what a constructor refuses.
#[derive_shrink_wrap(borrowed, owned)]
#[derive(Debug, PartialEq)]
struct RawSpan {
    start: Tick,
    end: Tick,
}

#[derive_shrink_wrap(borrowed, owned)]
#[derive(Debug, PartialEq)]
struct RawSegment {
    a0: Tick,
    a1: Option<Tick>,
    b0: Tick,
    slope: Ratio64,
    error: u64,
}

#[test]
fn round_trips() {
    rt(&ClockKey(u64::MAX));
    rt(&Tick(i64::MIN));
    rt(&Ticks(-1));
    let span = TickSpan::new(Tick(-3), Tick(3)).expect("ordered");
    rt(&span);
    rt(&At::new(ClockKey(1), Tick(-1)));
    rt(&ClockSpan { clock: ClockKey(1), span });
    rt(&Period::new(Ratio64::new(62_500, 3).expect("positive")));
    rt(&segment(-5, Some(1_000_000), 7));
    for origin in [
        ClockOrigin::Free,
        ClockOrigin::Boot,
        ClockOrigin::UnixEpoch,
        ClockOrigin::MediaStart,
        ClockOrigin::RunStart,
        ClockOrigin::Epoch,
    ] {
        rt(&origin);
    }
}

#[test]
fn raw_layouts_match() {
    let span = TickSpan::new(Tick(4), Tick(5)).expect("ordered");
    assert_eq!(rt(&span), rt(&RawSpan { start: Tick(4), end: Tick(5) }));
    let raw = RawSegment {
        a0: Tick(-5),
        a1: Some(Tick(9)),
        b0: Tick(7),
        slope: slope(),
        error: 12,
    };
    assert_eq!(rt(&segment(-5, Some(9), 7)), rt(&raw));
}

#[test]
fn constructor_rules_hold_on_the_wire() {
    let backwards = RawSpan { start: Tick(5), end: Tick(4) }.to_ww_bytes_owned().expect("encodes");
    assert!(TickSpan::from_ww_bytes_owned(&backwards).is_err());
    let empty = RawSegment {
        a0: Tick(9),
        a1: Some(Tick(9)),
        b0: Tick(0),
        slope: slope(),
        error: 0,
    };
    assert!(MapSegment::from_ww_bytes_owned(&empty.to_ww_bytes_owned().expect("encodes")).is_err());
    // overlapping, then decreasing segments
    for segments in [
        vec![segment(0, Some(10), 0), segment(5, None, 1000)],
        vec![segment(0, Some(10), 1000), segment(10, None, 0)],
    ] {
        let def = ClockMapDefOwned { from: ClockKey(2), to: ClockKey(1), segments, one_way: false };
        assert!(ClockMap::try_from(&def).is_err());
        assert!(ClockMapDefOwned::from_ww_bytes_owned(&def.to_ww_bytes_owned().expect("encodes")).is_err());
        let bytes = def.to_ww_bytes_owned().expect("encodes");
        assert!(ClockMapDef::from_ww_bytes(&bytes).is_err());
    }
}

/// A clock that counts places has neither rate nor resolution: its record holds 1 for each, and nothing else is read.
#[test]
fn a_clock_of_places_and_its_fillers() {
    let rows = Clock::order(ClockKey(5), "rows".into());
    let def = ClockDefOwned::from(&rows);
    assert_eq!(
        (def.origin, def.rate.value, def.resolution.value),
        (ClockOrigin::Order, Magnitude::ONE, Magnitude::ONE)
    );
    let bytes = rt(&def);
    assert_eq!(Clock::from_def(&ClockDef::from_ww_bytes(&bytes).expect("decodes")).expect("valid"), rows);
    let paced = ClockDefOwned { rate: Rate::new(Magnitude::pow10(9)), ..def };
    let bytes = paced.to_ww_bytes_owned().expect("encodes");
    let read = ClockDef::from_ww_bytes(&bytes).map(|d| Clock::from_def(&d));
    assert!(!matches!(read, Ok(Ok(_))), "a rate on a clock without one: {read:?}");
}

#[test]
fn clock_and_map_records() {
    let c = clock();
    let def = ClockDefOwned::from(&c);
    rt(&def);
    assert_eq!(Clock::try_from(&def).expect("valid"), c);
    let bytes = def.to_ww_bytes_owned().expect("encodes");
    assert_eq!(Clock::from_def(&ClockDef::from_ww_bytes(&bytes).expect("decodes")).expect("valid"), c);
    assert_eq!(c.to_def().label, "host");
    // a resolution under one tick goes on the wire, and the clock refuses it
    let fine = ClockDefOwned { resolution: Resolution::new(Magnitude::pow10(-12)), ..def };
    assert!(Clock::try_from(&fine).is_err());

    let map = ClockMap::new(
        ClockKey(2),
        ClockKey(1),
        vec![segment(-5, Some(1_000_000), 7), segment(1_000_000, None, 20_000_000_000)],
    )
    .expect("increasing");
    let def = ClockMapDefOwned::from(&map);
    let bytes = rt(&def);
    assert_eq!(ClockMap::try_from(&def).expect("valid"), map);
    assert_eq!(ClockMap::from_def(&ClockMapDef::from_ww_bytes(&bytes).expect("decodes")).expect("valid"), map);
    let mut scratch = [0u8; 256];
    assert_eq!(map.to_def().to_ww_bytes(&mut scratch).expect("encodes"), bytes.as_slice());
}

#[test]
fn a_one_way_map_keeps_its_kind_on_the_wire() {
    // a replay: source ticks [100, 200) again from video tick 1000
    let map = ClockMap::one_way(ClockKey(3), ClockKey(1), vec![segment(0, Some(1_000), 0), segment(1_000, Some(1_100), 100)])
        .expect("ordered sources");
    let def = ClockMapDefOwned::from(&map);
    assert!(def.one_way);
    let bytes = rt(&def);
    let back = ClockMap::from_def(&ClockMapDef::from_ww_bytes(&bytes).expect("decodes")).expect("valid");
    assert_eq!(back, map);
    assert!(back.is_one_way());
    // the same segments as a two-way map don't decode: they go back
    let two_way = ClockMapDefOwned { one_way: false, ..def };
    assert!(ClockMapDefOwned::from_ww_bytes_owned(&two_way.to_ww_bytes_owned().expect("encodes")).is_err());
}
