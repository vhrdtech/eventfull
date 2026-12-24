//! Ticks of several clocks in one order.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

use eventfull_time::{ClockKey, ClockMap, MapSegment, Rounding, Tick};
use ww_tape::{ClockMapOwned, ClockNum};

/// The clock maps of a feed that order its tracks, both ways of one counted as two. A run has a map for each clock beside
/// the first and one for each epoch; the groups are found anew at each map, so more would only cost time.
const MAPS_MAX: usize = 1024;

/// The maps between a clock and the one its group compares in: a device's clock over its host's, with some to spare.
const PATH_MAX: usize = 8;

/// The clocks that have maps between them, in groups: ticks within a group compare, those of two groups do not.
#[derive(Debug, Default)]
pub(super) struct Clocks {
    /// By the clock mapped, then by the clock it is mapped to; each map with its inverse
    maps: BTreeMap<ClockNum, BTreeMap<ClockNum, Arc<ClockMap>>>,
    places: BTreeMap<ClockNum, Place>,
}

/// Where a clock stands in its group.
#[derive(Debug)]
struct Place {
    /// The clock whose ticks the group compares in
    group: ClockNum,
    /// The maps from the clock to that one, in order
    path: Vec<Arc<ClockMap>>,
}

impl Clocks {
    /// Takes a map; whether it changed the order. A map that has no inverse orders nothing, and one past [MAPS_MAX]
    /// neither: its clocks count as apart.
    pub(super) fn define(&mut self, map: &ClockMapOwned) -> bool {
        let known = self.maps.get(&map.from).and_then(|m| m.get(&map.to));
        if known.is_none() && self.maps.values().map(BTreeMap::len).sum::<usize>() >= MAPS_MAX {
            return false;
        }
        // a map says no more than which numbers it is between
        let key = |clock: ClockNum| ClockKey(u64::from(clock.get()));
        let segments: Option<Vec<MapSegment>> = map
            .segments
            .iter()
            .map(|s| MapSegment::new(Tick(s.a0), s.a1.map(Tick), Tick(s.b0), s.slope, s.error))
            .collect();
        let there = segments.and_then(|s| ClockMap::new(key(map.from), key(map.to), s).ok());
        let there = there.filter(|m| !m.segments().is_empty());
        let Some((there, back)) = there.and_then(|there| there.inverse().ok().map(|back| (there, back))) else {
            return false;
        };
        if known.is_some_and(|m| **m == there) {
            return false;
        }
        self.maps.entry(map.from).or_default().insert(map.to, Arc::new(there));
        self.maps.entry(map.to).or_default().insert(map.from, Arc::new(back));
        self.group();
        true
    }

    /// The group of `clock`, and its tick `tick` as the group compares it.
    pub(super) fn place(&self, clock: ClockNum, tick: i64) -> (ClockNum, i64) {
        match self.places.get(&clock) {
            Some(place) => (place.group, place.path.iter().fold(tick, |t, map| through(map, t))),
            None => (clock, tick),
        }
    }

    /// Finds the groups anew, each from its lowest clock on by the shortest paths. A clock past [PATH_MAX] begins another.
    fn group(&mut self) {
        self.places.clear();
        let mut left: BTreeSet<ClockNum> = self.maps.keys().copied().collect();
        while let Some(group) = left.pop_first() {
            self.places.insert(group, Place { group, path: Vec::new() });
            let mut reached = VecDeque::from([group]);
            while let Some(near) = reached.pop_front() {
                if self.places.get(&near).is_none_or(|p| p.path.len() >= PATH_MAX) {
                    continue;
                }
                for far in self.maps.get(&near).into_iter().flat_map(BTreeMap::keys) {
                    let Some(map) = self.maps.get(far).and_then(|m| m.get(&near)).filter(|_| left.remove(far)) else {
                        continue;
                    };
                    let rest = self.places.get(&near).map(|p| p.path.as_slice()).unwrap_or_default();
                    let path = std::iter::once(map).chain(rest).cloned().collect();
                    self.places.insert(*far, Place { group, path });
                    reached.push_back(*far);
                }
            }
        }
    }
}

/// `tick` through `map`, never decreasing over all ticks: only for order. A tick that no segment maps goes by the line of
/// the segment before it, else of the first, and stays below the segment after it.
fn through(map: &ClockMap, tick: i64) -> i64 {
    let segments = map.segments();
    let after = segments.partition_point(|s| s.a0().0 <= tick);
    let Some(segment) = segments.get(after.saturating_sub(1)) else {
        return tick;
    };
    let past = if tick < segment.a0().0 { i64::MIN } else { i64::MAX };
    let mapped = segment.map_line(Tick(tick), Rounding::Floor).map_or(past, |t| t.0);
    match segments.get(after) {
        Some(next) => mapped.min(next.b0().0),
        None => mapped,
    }
}
