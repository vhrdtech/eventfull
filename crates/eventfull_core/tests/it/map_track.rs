//! Map tracks: identity per clock pair, items to a map.

use eventfull_core::{ClockKey, MapError, MapItem, MapSegment, Tick, TrackId, map_of_items, map_track_identity, map_track_pair};
use eventfull_time::{At, Ratio64, Rounding};
use shrink_wrap::prelude::*;

const DEVICE: ClockKey = ClockKey(0x10);
const HOST: ClockKey = ClockKey(0xfeed_0000_0000_0001);

fn item(b0: i64, error: u64) -> MapItem {
    MapItem {
        b0: Tick(b0),
        slope: Ratio64::new(20_001, 20).expect("positive"),
        error,
        one_way: false,
    }
}

#[test]
fn a_map_track_has_one_identity_per_ordered_pair() {
    let there = map_track_identity(DEVICE, HOST);
    let back = map_track_identity(HOST, DEVICE);
    assert_ne!(there.id(), back.id());
    let dims = there.dimensions.iter().map(|d| (d.name.as_str(), d.value.as_str()));
    assert_eq!(map_track_pair(there.key, dims), Some((DEVICE, HOST)));
    let none: [(&str, &str); 0] = [];
    assert_eq!(map_track_pair(there.key, none), None, "a map track names both clocks");
    let dims = there.dimensions.iter().map(|d| (d.name.as_str(), d.value.as_str()));
    assert_eq!(map_track_pair(there.key ^ 1, dims), None, "another key is no map track");
    assert_ne!(there.id(), TrackId(0));
}

#[test]
fn items_make_a_map_and_an_open_item_runs_to_the_next() {
    // [0, 1000) closed, then open from 2000 to the item at 5000, then open to the end
    let items = [
        (Tick(0), Tick(1_000), item(0, 1)),
        (Tick(2_000), Tick(2_000), item(3_000_000, 2)),
        (Tick(5_000), Tick(5_000), item(9_000_000, 3)),
    ];
    let map = map_of_items(DEVICE, HOST, items).expect("increasing");
    let ends: Vec<(i64, Option<i64>, u64)> = map.segments().iter().map(|s| (s.a0().0, s.a1().map(|t| t.0), s.error())).collect();
    assert_eq!(ends, vec![(0, Some(1_000), 1), (2_000, Some(5_000), 2), (5_000, None, 3)]);
    assert!(!map.is_one_way());
    assert!(map.convert(At::new(DEVICE, Tick(1_500)), Rounding::Floor).is_err(), "between items is unmapped");
    // the item of a segment gives the segment back
    for s in map.segments() {
        let (start, end, i) = MapItem::of_segment(s, false);
        let back = map_of_items(DEVICE, HOST, [(start, end, i)]).expect("one segment");
        let first = back.segments().first().expect("one");
        assert_eq!((first.a0(), first.b0(), first.slope(), first.error()), (s.a0(), s.b0(), s.slope(), s.error()));
    }
}

#[test]
fn a_one_way_item_makes_the_map_one_way_and_bad_items_are_refused() {
    let replay = MapItem { one_way: true, ..item(0, 0) };
    let map = map_of_items(DEVICE, HOST, [(Tick(0), Tick(10), item(0, 0)), (Tick(10), Tick(20), replay)]).expect("one-way");
    assert!(map.is_one_way());
    assert_eq!(map.inverse(), Err(MapError::OneWay));
    // two open items at one tick, and a decreasing pair in a two-way map
    let twice = [(Tick(5), Tick(5), item(0, 0)), (Tick(5), Tick(5), item(10, 0))];
    assert_eq!(map_of_items(DEVICE, HOST, twice), Err(MapError::Unordered { index: 0 }));
    let back = [(Tick(0), Tick(10), item(100, 0)), (Tick(10), Tick(20), item(0, 0))];
    assert_eq!(map_of_items(DEVICE, HOST, back), Err(MapError::NotIncreasing { index: 1 }));
}

#[test]
fn a_map_item_round_trips() {
    let i = MapItem { one_way: true, ..item(-7, 12) };
    let bytes = i.to_ww_bytes_owned().expect("encodes");
    assert_eq!(MapItem::from_ww_bytes(&bytes).expect("decodes"), i);
    let s = MapSegment::new(Tick(3), None, Tick(9), Ratio64::ONE, 0).expect("not empty");
    assert_eq!(
        MapItem::of_segment(&s, false).2,
        MapItem { b0: Tick(9), slope: Ratio64::ONE, error: 0, one_way: false }
    );
}
