//! Where an icon lane's ticks lie along its axis: on the axis' own clock, or through a clock map (TL-391).
//!
//! A sampled icon stands at a multiple of the lane's step on the axis' clock, so lanes of any clock space their icons alike,
//! and reads the last tick of its track at or before it. An item's icon stands where the map puts the item's start. A tick of
//! the axis in no segment of the map has no icon, and an item starting in none is drawn nowhere and counted nowhere.

use eventfull_store::StoreError;
use eventfull_time::{Clock, FloatSecs, Rounding, Tick};

use super::IconLaneInput;
use crate::axis::TimeAxis;
use crate::events::EventLayers;
use crate::frames::along_of;
use crate::lane_map::{LaneMap, Place, Unplaced};

/// The axis of an icon lane and how its track's ticks land there.
#[derive(Clone, Copy)]
pub(super) struct Along<'a> {
    axis: &'a TimeAxis,
    /// The axis' clock.
    pub(super) clock: &'a Clock,
    place: Place<'a>,
    map: Option<LaneMap<'a>>,
}

/// The items an icon stands for.
pub(super) struct StandsFor {
    /// The ordinal past the last of them.
    pub(super) end: u64,
    /// How many there are from the first one counted, without those drawn nowhere.
    pub(super) count: u64,
    /// The first ordinal of the next icon.
    pub(super) next: u64,
}

impl<'a> Along<'a> {
    pub(super) fn new(input: &IconLaneInput<'a>) -> Result<Self, Unplaced> {
        Ok(Self {
            axis: input.axis,
            clock: input.map.map_or(input.clock, |m| m.axis_clock),
            place: Place::new(input.axis, input.clock, input.map)?,
            map: input.map,
        })
    }

    /// The tick of the axis' clock at `along`, past the window's ends at its scale.
    pub(super) fn tick_at(&self, along: f64, r: Rounding) -> Option<Tick> {
        self.axis.anchor().tick_at(self.clock, offset_past(self.axis, along), r)
    }

    /// Where tick `t` of the axis' clock lies.
    pub(super) fn of_axis(&self, t: Tick) -> Option<f64> {
        self.axis.offset_of(self.clock, t).map(|s| along_of(self.axis, s))
    }

    /// Where tick `t` of the track lies; none in a hole of the map.
    pub(super) fn of_track(&self, t: Tick) -> Option<f64> {
        Some(self.place.along(self.axis, t)).filter(|along| along.is_finite())
    }

    /// The last tick of the track at or before tick `t` of the axis' clock; none in a hole of the map.
    pub(super) fn at_or_before(&self, t: Tick) -> Option<Tick> {
        self.map.map_or(Some(t), |m| m.track_tick(t))
    }

    /// The first tick of the track at or after tick `t` of the axis' clock; none where the map ends before.
    pub(super) fn at_or_after(&self, t: Tick) -> Option<Tick> {
        self.map.map_or(Some(t), |m| m.track_tick_from(t))
    }

    /// The first stretch of the track's ticks from `from` up to `until` that the map puts nowhere, its end not in it.
    pub(super) fn hole(&self, from: Tick, until: Tick) -> Option<(Tick, Tick)> {
        self.map?.hole(from, until)
    }

    /// The items over `layers` an icon at `tick` of the track stands for, from ordinal `first` up to those that start at
    /// `until`, none for all that follow.
    pub(super) fn stands_for(
        &self,
        layers: EventLayers<'_, '_>,
        first: u64,
        (tick, until): (Tick, Option<Tick>),
    ) -> Result<StandsFor, StoreError> {
        let next = match until {
            Some(until) => layers.lower_bound(until.0)?,
            None => layers.end_ordinal(),
        }
        .max(first);
        let (mut end, mut count) = (next, next - first);
        let until = until.unwrap_or(Tick(i64::MAX));
        let mut at = tick;
        while let Some((from, to)) = self.hole(at, until) {
            let past = if to == until {
                next
            } else {
                layers.lower_bound(to.0)?.clamp(first, next)
            };
            let nowhere = layers.lower_bound(from.0)?.clamp(first, past);
            count -= past - nowhere;
            if to == until {
                end = nowhere;
                break;
            }
            at = to;
        }
        Ok(StandsFor { end, count, next })
    }
}

/// The time from the axis' anchor at `along`, past the window's ends at its scale.
fn offset_past(axis: &TimeAxis, along: f64) -> FloatSecs {
    let per = axis.s_per_px();
    if along < 0.0 {
        axis.start() + FloatSecs::of(along * per)
    } else if along > axis.len_px() {
        axis.end() + FloatSecs::of((along - axis.len_px()) * per)
    } else {
        axis.offset_through(along)
    }
}
