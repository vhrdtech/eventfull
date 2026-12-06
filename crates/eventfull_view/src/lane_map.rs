//! The map a lane on another clock than its axis' is drawn through (CORE-28).

use eventfull_time::{Clock, ClockMap};

/// The map a lane is drawn through: from the track's clock to the axis' clock.
#[derive(Debug, Clone, Copy)]
pub struct LaneMap<'a> {
    /// The map from the track's clock to the axis' clock.
    pub map: &'a ClockMap,
    /// The axis' clock, the map's target.
    pub axis_clock: &'a Clock,
}
