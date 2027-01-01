//! The definitions that tracks of a store need in a feed, numbered as the feed numbers them.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use eventfull_core::{RunId, TrackId};
use eventfull_store::describe::{Described, clock_to_tape, segment_to_tape, track_def_id};
use eventfull_time::{Clock, ClockKey};
use shrink_wrap::prelude::*;
use ww_self::signature::api_hash;
use ww_tape::{ClockMapOwned, ClockNum, Definitions, Describe, DescribeOwned, Slot, TrackRepeat};

use crate::numbering::Numbering;
use crate::source::{SourceError, StoreTrack};

/// Numbers the clocks of the runs of a feed: each clock of each run is one of its own, and keeps its number at every
/// attach, also of a source made after a restart: the number comes from the run and the key. The numbers a store gives
/// are no guide: a run has others once it is closed.
#[derive(Debug, Default)]
pub(crate) struct Definer {
    clocks: BTreeMap<(RunId, ClockKey), ClockNum>,
    /// The numbers of `clocks`
    taken: BTreeSet<ClockNum>,
    /// What was given of each since the beginning: a run may replace a map
    given: BTreeMap<Slot, Arc<[u8]>>,
    /// Whose numbers each track has: once told, a feed keeps them at every attach
    numberings: BTreeMap<(RunId, TrackId), Whose>,
}

/// Whose numbers a track has in the feed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Whose {
    /// Those of its run.
    Run,
    /// Those of the run that its run is a copy of.
    Source(Numbering),
}

impl Whose {
    /// The numbers of the run it is a copy of; None for those of its own.
    pub(crate) fn source(self) -> Option<Numbering> {
        match self {
            Self::Run => None,
            Self::Source(numbering) => Some(numbering),
        }
    }
}

impl From<Option<Numbering>> for Whose {
    fn from(source: Option<Numbering>) -> Self {
        source.map_or(Self::Run, Self::Source)
    }
}

/// What defines a track.
pub(crate) struct Defined {
    pub(crate) id: TrackId,
    /// The records not given before as they are now, in an order in which each can be taken: see [in_order]
    pub(crate) records: Vec<Arc<[u8]>>,
    /// The track's own
    pub(crate) track: Arc<[u8]>,
}

impl Definer {
    /// Every definition is to be given again, under the numbers it had.
    pub(crate) fn begin_again(&mut self) {
        self.given.clear();
    }

    /// Whose numbers `track` has in the feed; None when it was not told yet.
    pub(crate) fn told(&self, track: &StoreTrack) -> Option<Whose> {
        self.numberings.get(&(track.run, track.id)).copied()
    }

    /// Whose numbers `track` has from now on.
    pub(crate) fn tell(&mut self, track: &StoreTrack, whose: Whose) {
        self.numberings.insert((track.run, track.id), whose);
    }

    /// What each of `tracks`, all of `run`, needs of `described`, the run's definitions.
    pub(crate) fn tracks(&mut self, run: RunId, tracks: &[StoreTrack], described: &Described) -> Result<Vec<Defined>, SourceError> {
        let records = self.records(run, tracks, described)?;
        let records: Result<Vec<Vec<u8>>, _> = records.iter().map(|r| r.to_ww_bytes_owned()).collect();
        let records = records.map_err(SourceError::Record)?;
        let mut definitions = Definitions::new();
        definitions
            .take_items(records.iter().map(Vec::as_slice))
            .map_err(|e| SourceError::Definition(Box::new(e)))?;
        let mut out = Vec::new();
        for track in tracks {
            let own = definitions.get(&Slot::Track { number: track.number }).ok_or(SourceError::NoTrack(*track))?;
            let mut records = Vec::new();
            for slot in in_order(&definitions, definitions.needs(track.number))? {
                let Some(record) = definitions.get(&slot) else { continue };
                if self.given.get(&slot).is_none_or(|given| **given != *record) {
                    let record: Arc<[u8]> = Arc::from(record);
                    self.given.insert(slot, Arc::clone(&record));
                    records.push(record);
                }
            }
            out.push(Defined { id: track.id, records, track: Arc::from(own) });
        }
        Ok(out)
    }

    /// The clocks, maps and bundles of `run` and its `tracks`, with the numbers of the feed.
    pub(crate) fn records(&mut self, run: RunId, tracks: &[StoreTrack], described: &Described) -> Result<Vec<DescribeOwned>, SourceError> {
        let mut records = Vec::new();
        let key = |number: u32| described.clocks.get(&number).map(Clock::key);
        for clock in described.clocks.values() {
            let number = self.clock(run, clock.key());
            records.push(DescribeOwned::Clock(clock_to_tape(number.get(), clock)));
        }
        for ((from, to), map) in &described.maps {
            let segments: Option<Vec<_>> = map.segments().iter().map(segment_to_tape).collect();
            let segments = segments.ok_or(SourceError::Map(run))?;
            let (from, to) = key(*from).zip(key(*to)).ok_or(SourceError::Map(run))?;
            let (from, to) = (self.clock(run, from), self.clock(run, to));
            records.push(DescribeOwned::Map(ClockMapOwned { from, to, segments }));
        }
        for (hash, bytes) in &described.bundles {
            records.push(DescribeOwned::Bundle { hash: hash.clone(), bytes: bytes.to_vec() });
        }
        let by_id: BTreeMap<TrackId, _> = described.tracks.values().map(|d| (track_def_id(d), d)).collect();
        for track in tracks {
            let mut def = (*by_id.get(&track.id).ok_or(SourceError::NoTrack(*track))?).clone();
            if def.repeat != TrackRepeat::Stream {
                return Err(SourceError::StateTrack(*track));
            }
            def.number = track.number;
            // tracks of two runs may have one id, and the numbers may be those of a run before
            let first = self.numberings.get(&(run, track.id)).and_then(|whose| whose.source());
            def.owner = first.map_or(run, |n| n.source).to_tape().0;
            let clock = key(def.clock.get()).ok_or(SourceError::NoTrack(*track))?;
            def.clock = self.clock(run, clock);
            records.push(DescribeOwned::Track(def));
        }
        Ok(records)
    }

    /// The number in the feed of clock `key` of `run`.
    fn clock(&mut self, run: RunId, key: ClockKey) -> ClockNum {
        if let Some(number) = self.clocks.get(&(run, key)) {
            return *number;
        }
        let mut number = clock_number(run, key);
        while !self.taken.insert(number) {
            number = ClockNum::new(number.get().wrapping_add(1));
        }
        self.clocks.insert((run, key), number);
        number
    }
}

/// The number of clock `key` of `run` in every feed. Two clocks of a feed that share one are a rare chance; the later one
/// takes the next, which a source made after a restart may see the other way round. The receiver then refuses the feed.
fn clock_number(run: RunId, key: ClockKey) -> ClockNum {
    let mut named = run.to_tape().0.to_vec();
    named.extend_from_slice(&key.0.to_le_bytes());
    let [a, b, c, d, ..] = api_hash(&named);
    ClockNum::new(u32::from_le_bytes([a, b, c, d]))
}

/// `needed`, what a track needs, so that each definition follows those it names. An epoch clock is not valid without
/// its link: the clock it links to comes before it, the link directly after it.
fn in_order(definitions: &Definitions, needed: Vec<Slot>) -> Result<Vec<Slot>, SourceError> {
    let mut links: BTreeMap<ClockNum, Vec<ClockNum>> = BTreeMap::new();
    let mut clocks = Vec::new();
    for slot in &needed {
        match slot {
            Slot::Clock { number } => clocks.push(*number),
            Slot::Map { from, to } => {
                let record = definitions.get(slot).unwrap_or_default();
                if let Describe::Map(map) = Describe::from_ww_bytes(record).map_err(SourceError::Record)?
                    && map.is_epoch_link()
                {
                    links.entry(*from).or_default().push(*to);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    let mut placed = BTreeSet::new();
    loop {
        let before = placed.len();
        clocks.retain(|clock| {
            let to = links.get(clock).map(Vec::as_slice).unwrap_or_default();
            if !to.iter().all(|t| placed.contains(t)) {
                return true;
            }
            placed.insert(*clock);
            out.push(Slot::Clock { number: *clock });
            out.extend(to.iter().map(|to| Slot::Map { from: *clock, to: *to }));
            false
        });
        if placed.len() == before {
            break;
        }
    }
    // clocks left link to each other in a ring, which no epoch clock of a store does
    out.extend(clocks.into_iter().map(|number| Slot::Clock { number }));
    let there: BTreeSet<Slot> = out.iter().copied().collect();
    out.extend(needed.into_iter().filter(|slot| !there.contains(slot)));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use eventfull_time::{ClockMap, ClockOrigin, Rate, Tick};
    use ww_tape::samples::Scalar;
    use ww_tape::{ElementDesc, EventsDef, ItemNum, ItemsOwned, Magnitude, Segment, TrackDefOwned, TrackKindOwned, TrackNum};

    use super::*;

    /// A store cannot hold an epoch clock yet, so the order is tested here and not through a feed.
    #[test]
    fn an_epoch_clock_follows_the_clock_it_links_to_and_its_link_follows_it() {
        let clock = |key: u64, origin| {
            Clock::with_tick_resolution(ClockKey(key), origin, Rate::new(Magnitude::pow10(9)), format!("clock {key}")).expect("a clock")
        };
        let def = TrackDefOwned {
            number: TrackNum::new(1),
            key: ww_tape::track_key(0xfeed, &[Segment::Name("events")]),
            clock: ClockNum::new(1),
            dimensions: vec![],
            items: ItemsOwned::Numbers { element: ElementDesc::of_scalar(Scalar::U8, 1), unit: None },
            label: "events".into(),
            repeat: TrackRepeat::Stream,
            kind: TrackKindOwned::Events(EventsDef::INSTANTS),
            owner: [0; 32],
            relations: vec![],
            defined_twice: false,
        };
        let id = track_def_id(&def);
        let link = |from, to| ClockMap::offset(ClockKey(from), ClockKey(to), Tick(0), Tick(100));
        // the newest epoch has the lowest number: the order of the numbers is the wrong one
        let mut described = Described::default();
        described.clocks = BTreeMap::from([
            (1, clock(1, ClockOrigin::Epoch)),
            (2, clock(2, ClockOrigin::Epoch)),
            (3, clock(3, ClockOrigin::Boot)),
        ]);
        described.maps = BTreeMap::from([((1, 2), link(1, 2)), ((2, 3), link(2, 3))]);
        described.tracks = BTreeMap::from([(1, def)]);

        let run = RunId { record: [1; 16], nonce: 0 };
        let key_of = |number: ClockNum| [1, 2, 3].into_iter().find(|key| clock_number(run, ClockKey(*key)) == number);
        let track = StoreTrack {
            number: TrackNum::new(9),
            run,
            id,
            first_item: ItemNum::ZERO,
            known_to: None,
        };
        let mut definer = Definer::default();
        let defined = definer.tracks(run, &[track], &described).expect("definitions that go together");
        let [defined] = defined.as_slice() else {
            panic!("one track");
        };
        let mut order = Vec::new();
        for record in &defined.records {
            order.push(match Describe::from_ww_bytes(record).expect("a record") {
                Describe::Clock(c) => c.label.to_owned(),
                Describe::Map(m) => format!("{:?} to {:?}", key_of(m.from), key_of(m.to)),
                Describe::Track(t) => format!("track {}", t.number.get()),
                other => panic!("not needed: {other:?}"),
            });
        }
        assert_eq!(
            order,
            [
                "clock 3",
                "clock 2",
                "Some(2) to Some(3)",
                "clock 1",
                "Some(1) to Some(2)",
                "track 9"
            ],
            "each after those it needs"
        );
        let again = definer.tracks(run, &[track], &described).expect("the same definitions");
        assert!(again.iter().all(|d| d.records.is_empty()), "what was given is not given again");

        described.maps.insert((2, 3), ClockMap::offset(ClockKey(2), ClockKey(3), Tick(0), Tick(101)));
        let again = definer.tracks(run, &[track], &described).expect("another map of the same clocks");
        let given: Vec<_> = again.iter().flat_map(|d| &d.records).collect();
        let [record] = given.as_slice() else {
            panic!("the map alone: {given:?}");
        };
        let map = Describe::from_ww_bytes(record).expect("a record");
        assert!(
            matches!(map, Describe::Map(ref m) if (key_of(m.from), key_of(m.to)) == (Some(2), Some(3))),
            "that replaces it: {map:?}"
        );
    }
}
