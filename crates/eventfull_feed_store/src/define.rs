//! The definitions that tracks of a store need in a feed, numbered as the feed numbers them.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use eventfull_core::RunId;
use eventfull_store::describe::{Described, clock_to_tape, segment_to_tape, track_def_id};
use shrink_wrap::prelude::*;
use ww_tape::{ClockMapOwned, ClockNum, Definitions, DescribeOwned, Slot};

use crate::source::{SourceError, StoreTrack};

/// Numbers the clocks of the runs of a feed: each clock of each run is one of its own.
#[derive(Debug, Default)]
pub(crate) struct Definer {
    clocks: BTreeMap<(RunId, u32), ClockNum>,
    given: BTreeSet<Slot>,
}

/// What defines a track.
pub(crate) struct Defined {
    /// The records not given before, in order
    pub records: Vec<Arc<[u8]>>,
    /// The track's own
    pub track: Vec<u8>,
}

impl Definer {
    /// What `track` needs of `described`, its run's definitions.
    pub(crate) fn track(&mut self, track: &StoreTrack, described: &Described) -> Result<Defined, SourceError> {
        let mut def = described
            .tracks
            .values()
            .find(|d| track_def_id(d) == track.id)
            .cloned()
            .ok_or(SourceError::NoTrack(*track))?;
        def.number = track.number;
        def.owner = track.run.to_tape().0;
        def.clock = self.clock(track.run, def.clock.get());
        let mut records = Vec::new();
        for (number, clock) in &described.clocks {
            let number = self.clock(track.run, *number);
            records.push(DescribeOwned::Clock(clock_to_tape(number.get(), clock)));
        }
        for ((from, to), map) in &described.maps {
            let segments: Option<Vec<_>> = map.segments().iter().map(segment_to_tape).collect();
            let segments = segments.ok_or(SourceError::Map(*track))?;
            let (from, to) = (self.clock(track.run, *from), self.clock(track.run, *to));
            records.push(DescribeOwned::Map(ClockMapOwned { from, to, segments }));
        }
        for (hash, bytes) in &described.bundles {
            records.push(DescribeOwned::Bundle { hash: hash.clone(), bytes: bytes.to_vec() });
        }
        records.push(DescribeOwned::Track(def));
        let records: Result<Vec<Vec<u8>>, _> = records.iter().map(|r| r.to_ww_bytes_owned()).collect();
        let records = records.map_err(SourceError::Record)?;
        let track_record = records.last().cloned().unwrap_or_default();
        let mut definitions = Definitions::new();
        definitions
            .take_items(records.iter().map(Vec::as_slice))
            .map_err(|e| SourceError::Definition(Box::new(e)))?;
        let needed = definitions.needs(track.number);
        let given = needed.iter().filter(|slot| self.given.insert(**slot)).filter_map(|slot| definitions.get(slot));
        Ok(Defined { records: given.map(Arc::from).collect(), track: track_record })
    }

    /// The number in the feed of clock `number` of `run`.
    fn clock(&mut self, run: RunId, number: u32) -> ClockNum {
        let next = u32::try_from(self.clocks.len()).unwrap_or(u32::MAX).saturating_add(1);
        *self.clocks.entry((run, number)).or_insert(ClockNum::new(next))
    }
}
