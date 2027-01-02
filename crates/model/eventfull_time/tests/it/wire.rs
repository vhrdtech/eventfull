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

/// A record of a clock has a rate, and one that counts places has none.
#[test]
fn a_clock_of_places_has_no_record() {
    let rows = Clock::places(ClockKey(5), "rows".into());
    assert_eq!(rows.to_def().map(drop), Err(ClockError::PlacesRate));
    assert_eq!(ClockDefOwned::try_from(&rows), Err(ClockError::PlacesRate));
}

#[test]
fn clock_and_map_records() {
    let c = clock();
    let def = ClockDefOwned::try_from(&c).expect("counts time");
    rt(&def);
    assert_eq!(Clock::try_from(&def).expect("valid"), c);
    let bytes = def.to_ww_bytes_owned().expect("encodes");
    assert_eq!(Clock::from_def(&ClockDef::from_ww_bytes(&bytes).expect("decodes")).expect("valid"), c);
    assert_eq!(c.to_def().expect("counts time").label, "host");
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

/// The fields of a moment without its rules.
#[derive_shrink_wrap(borrowed, owned)]
#[derive(Debug, PartialEq)]
struct RawMoment {
    tick: Tick,
    num: u128,
    den: u128,
}

fn bytes_of(moment: Moment) -> Vec<u8> {
    let bytes = rt(&MomentDef::from(moment));
    let back = MomentDef::from_ww_bytes_owned(&bytes).expect("decodes");
    assert_eq!(Moment::from(back), moment);
    bytes
}

#[test]
fn equal_moments_have_one_encoding() {
    let moment = |tick, num, den| Moment::new(Tick(tick), num, den).expect("below 1");
    for m in [
        moment(i64::MIN, 0, 1),
        moment(-1, 1, 1000),
        moment(i64::MAX, u128::MAX - 1, u128::MAX),
    ] {
        assert_eq!(bytes_of(m).len(), 41, "the numbers, and the length of the tick");
    }
    let half = bytes_of(moment(7, 1, 2));
    assert_eq!(half, bytes_of(moment(7, 500, 1000)));
    assert_eq!(half, rt(&RawMoment { tick: Tick(7), num: 1, den: 2 }));
    // the clamping conversion keeps 500/1000 as it comes
    let to_slow = MapSegment::new(Tick(0), None, Tick(0), Ratio64::new(1, 1000).expect("positive"), 0).expect("not empty");
    assert_eq!(half, bytes_of(Moment::at(Tick(7500)).along_clamped(&to_slow)));
    assert_eq!(bytes_of(Moment::at(Tick(7))), rt(&RawMoment { tick: Tick(7), num: 0, den: 1 }));
}

#[test]
fn a_bad_fraction_does_not_decode() {
    for (num, den) in [
        (0, 0),
        (1, 0),
        (1, 1),
        (3, 2),
        (u128::MAX, u128::MAX),
        (0, 2),
        (2, 4),
        (3 << 100, 9 << 100),
    ] {
        let bytes = RawMoment { tick: Tick(0), num, den }.to_ww_bytes_owned().expect("encodes");
        assert!(MomentDef::from_ww_bytes_owned(&bytes).is_err(), "{num} / {den}");
        assert!(MomentDef::from_ww_bytes(&bytes).is_err(), "{num} / {den}, borrowed");
    }
}

proptest::proptest! {
    #[test]
    fn hostile_bytes_of_a_moment_never_panic(bytes in proptest::collection::vec(proptest::prelude::any::<u8>(), 0..64), num in 0_u128..8, den in 0_u128..8, at in 0_usize..41, bit in 0_u8..8) {
        // any bytes, and a small fraction, good or bad, with one bit turned
        let mut turned = RawMoment { tick: Tick(-3), num, den }.to_ww_bytes_owned().expect("encodes");
        if let Some(byte) = turned.get_mut(at) {
            *byte ^= 1 << bit;
        }
        for bytes in [bytes, turned] {
            if let Ok(def) = MomentDef::from_ww_bytes_owned(&bytes) {
                let moment = Moment::from(def);
                let (num, den) = moment.fraction();
                proptest::prop_assert!(num < den);
                proptest::prop_assert_eq!(MomentDef::from(moment), def, "what was read is the one form");
            }
        }
    }
}
