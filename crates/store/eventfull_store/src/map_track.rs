//! Map tracks of a run: a producer's estimate of a clock map, one item per segment (CORE-28).
//!
//! [RunWriter::add_map_track] adds the map track from a clock of the run to another clock, by its key: an events
//! track on the source clock with `eventfull_core`'s [map track identity](eventfull_core::map_track_identity) for the
//! pair. [MapTrackWriter::push] appends a segment. The [clock graph](crate::clock_graph) reads the current map track
//! of each pair through the timeline.

use eventfull_core::{EventsDef, MAP_ITEM_PATH, MapItem, map_track_identity};
use eventfull_time::{Clock, ClockKey, MapSegment};
use shrink_wrap::prelude::*;
use ww_tape::{DimensionOwned, Ends, TrackDefOwned, TrackKindOwned};

use crate::error::{Refused, StoreError};
use crate::events::EventsWriter;
use crate::write::RunWriter;

/// The label of every map track; its dimensions tell the pairs apart.
pub const MAP_TRACK_LABEL: &str = "clock_map";

/// The definition of the map track numbered `number` from clock `from`, numbered `clock` in its run, to clock `to`.
pub fn map_track_def(number: u32, clock: u32, from: ClockKey, to: ClockKey) -> TrackDefOwned {
    let identity = map_track_identity(from, to);
    TrackDefOwned {
        number: ww_tape::TrackNum::new(number),
        key: eventfull_core::map_track_key(),
        clock: ww_tape::ClockNum::new(clock),
        dimensions: identity.dimensions.into_iter().map(|d| DimensionOwned { name: d.name, value: d.value }).collect(),
        items: ww_tape::ItemsOwned::ShrinkWrap(eventfull_core::type_ref_owned(MAP_ITEM_PATH)),
        label: MAP_TRACK_LABEL.to_owned(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: TrackKindOwned::Events(EventsDef { ends: Ends::Spans, flags: false }),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}

/// The handle of a map track: appends its segments in order of their first source tick.
pub struct MapTrackWriter {
    events: EventsWriter,
    one_way: bool,
}

impl MapTrackWriter {
    /// Append `segment`; one that runs to the end stays open until the next segment's start. A one-way map's
    /// segments may land on target ticks an earlier one landed on.
    pub fn push(&mut self, segment: &MapSegment) -> Result<(), StoreError> {
        let (start, end, item) = MapItem::of_segment(segment, self.one_way);
        self.events.push(start, end, 0, &item.to_ww_bytes_owned().map_err(StoreError::Encode)?)
    }

    /// The events track under the map track.
    pub fn events(&self) -> &EventsWriter {
        &self.events
    }
}

impl RunWriter {
    /// Add the map track from clock `from`, added to this run before, to clock `to`, as the next track number; a
    /// `one_way` map converts forward only ([ClockMap::one_way](eventfull_time::ClockMap::one_way)).
    /// [Refused::UnknownClock] when `from` was not added, [Refused::MapOfPlaces] when one of the two counts no time.
    pub fn add_map_track(&mut self, from: &Clock, to: ClockKey, one_way: bool) -> Result<MapTrackWriter, StoreError> {
        let clock = self.clock_number(from).ok_or(StoreError::Refused(Refused::UnknownClock { key: from.key() }))?;
        self.check_mapped([from.key(), to])?;
        let def = map_track_def(self.next_track_number()?, clock, from.key(), to);
        Ok(MapTrackWriter { events: self.add_events_track(&def)?, one_way })
    }
}
