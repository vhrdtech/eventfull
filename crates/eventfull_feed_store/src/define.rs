//! The definitions that tracks of a store need in a feed, numbered as the feed numbers them.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use eventfull_core::{RunId, TrackId};
use eventfull_store::describe::{Described, clock_to_tape, segment_to_tape, track_def_id};
use shrink_wrap::prelude::*;
use ww_tape::{ClockMapOwned, ClockNum, Definitions, Describe, DescribeOwned, Slot};

use crate::source::{SourceError, StoreTrack};

/// Numbers the clocks of the runs of a feed: each clock of each run is one of its own.
#[derive(Debug, Default)]
pub(crate) struct Definer {
    clocks: BTreeMap<(RunId, u32), ClockNum>,
    given: BTreeSet<Slot>,
}

/// What defines a track.
pub(crate) struct Defined {
    pub(crate) id: TrackId,
    /// The records not given before, in an order in which each can be taken: see [in_order]
    pub(crate) records: Vec<Arc<[u8]>>,
    /// The track's own
    pub(crate) track: Arc<[u8]>,
}

impl Definer {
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
            let needed = in_order(&definitions, definitions.needs(track.number))?;
            let given = needed.iter().filter(|slot| self.given.insert(**slot)).filter_map(|slot| definitions.get(slot));
            out.push(Defined {
                id: track.id,
                records: given.map(Arc::from).collect(),
                track: Arc::from(own),
            });
        }
        Ok(out)
    }

    /// The clocks, maps and bundles of `run` and its `tracks`, with the numbers of the feed.
    fn records(&mut self, run: RunId, tracks: &[StoreTrack], described: &Described) -> Result<Vec<DescribeOwned>, SourceError> {
        let mut records = Vec::new();
        for (number, clock) in &described.clocks {
            let number = self.clock(run, *number);
            records.push(DescribeOwned::Clock(clock_to_tape(number.get(), clock)));
        }
        for ((from, to), map) in &described.maps {
            let segments: Option<Vec<_>> = map.segments().iter().map(segment_to_tape).collect();
            let segments = segments.ok_or(SourceError::Map(run))?;
            let (from, to) = (self.clock(run, *from), self.clock(run, *to));
            records.push(DescribeOwned::Map(ClockMapOwned { from, to, segments }));
        }
        for (hash, bytes) in &described.bundles {
            records.push(DescribeOwned::Bundle { hash: hash.clone(), bytes: bytes.to_vec() });
        }
        let by_id: BTreeMap<TrackId, _> = described.tracks.values().map(|d| (track_def_id(d), d)).collect();
        for track in tracks {
            let mut def = (*by_id.get(&track.id).ok_or(SourceError::NoTrack(*track))?).clone();
            def.number = track.number;
            // tracks of two runs may have one id
            def.owner = run.to_tape().0;
            def.clock = self.clock(run, def.clock.get());
            records.push(DescribeOwned::Track(def));
        }
        Ok(records)
    }

    /// The number in the feed of clock `number` of `run`.
    fn clock(&mut self, run: RunId, number: u32) -> ClockNum {
        let next = u32::try_from(self.clocks.len()).unwrap_or(u32::MAX).saturating_add(1);
        *self.clocks.entry((run, number)).or_insert(ClockNum::new(next))
    }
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
