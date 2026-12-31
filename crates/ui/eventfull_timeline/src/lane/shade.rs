//! What a lane's filter says of the lane as it is laid out (TL-387).

use std::sync::Arc;

use eventfull_store::Store;
use eventfull_time::{Clock, ClockMap};
use eventfull_view::events::RowIndex;
use eventfull_view::filter::{FilterRefused, FilterState, LaneFilter, LaneParts, Shading};
use eventfull_view::icons::IconSource;
use eventfull_view::{LaneMap, TimeAxis};

use super::layout::LaneBody;
use super::reads::Readers;
use super::reads::filter::FilteredLane;

/// A lane's filter against what the lane shows.
#[derive(Debug)]
pub(crate) struct Filtered {
    /// The filter.
    filter: LaneFilter,
    /// What the lane shows, by run.
    parts: LaneParts,
    /// The lane's clock of the track.
    clock: Option<Clock>,
    /// What became of the filter.
    pub state: FilterState,
    /// What it says of the lane's body.
    pub body: Shading,
    /// Of its icon row (TL-186).
    pub icons: Shading,
    /// Of the stretches of a lane that is not whole laid out alone (TL-378), in their order.
    pub pieces: Vec<Shading>,
}

/// Where a lane is drawn: along an axis, through a map where the axis counts another clock than the track.
#[derive(Clone, Copy)]
pub(crate) struct ShadeOn<'a> {
    /// The axis.
    pub axis: &'a TimeAxis,
    /// The clock it counts.
    pub axis_clock: &'a Clock,
    /// The way from the track's clock to it.
    pub map: Option<&'a Arc<ClockMap>>,
    /// Each item's row, on a lane in rows.
    pub rows: Option<&'a RowIndex>,
}

impl Filtered {
    /// `filter` read against `lane`, drawn over another where `is_over`; a lane that does not read takes none.
    pub(crate) fn read(store: &Store, readers: &mut Readers, (lane, is_over): (&FilteredLane<'_>, bool), filter: LaneFilter) -> Self {
        let mut out = Self {
            filter,
            parts: LaneParts::None,
            clock: None,
            state: FilterState::Refused(FilterRefused::Unread),
            body: Shading::default(),
            icons: Shading::default(),
            pieces: Vec::new(),
        };
        out.renew(store, readers, (lane, is_over));
        out
    }

    /// Whether it holds `filter`.
    pub(crate) fn is_of(&self, filter: &LaneFilter) -> bool {
        self.filter == *filter
    }

    /// Reads `filter` against the same lane from now on.
    pub(crate) fn set(&mut self, filter: &LaneFilter) {
        self.filter.clone_from(filter);
    }

    /// Reads what the lane shows again.
    pub(crate) fn renew(&mut self, store: &Store, readers: &mut Readers, (lane, is_over): (&FilteredLane<'_>, bool)) {
        let Ok(parts) = readers.filter_parts(store, lane, &self.filter) else {
            (self.parts, self.state) = (LaneParts::None, FilterState::Refused(FilterRefused::Unread));
            return;
        };
        self.parts = parts;
        if is_over && matches!(self.parts, LaneParts::Time(_)) {
            (self.parts, self.state) = (LaneParts::None, FilterState::Refused(FilterRefused::DrawnOver));
            return;
        }
        if let (None, Some(facts)) = (&self.clock, lane.tracks.stored(lane.track))
            && let Ok(described) = readers.described(store, facts.run)
        {
            self.clock = described.clocks.values().find(|k| k.key() == facts.clock).cloned();
        }
        self.state = self.parts.state(&self.filter);
    }

    /// The lane's parts and the filter, where the lane takes it.
    pub(crate) fn taken(&self) -> Result<(&LaneParts, &LaneFilter), FilterRefused> {
        match self.state {
            FilterState::Shown(_) => Ok((&self.parts, &self.filter)),
            FilterState::Refused(why) => Err(why),
        }
    }

    /// Reads the verdicts of `body`, drawn on `on`, into `out`.
    pub(crate) fn shade(&self, body: &LaneBody, on: ShadeOn<'_>, out: &mut Shading) {
        let Ok(by) = self.taken() else {
            *out = Shading::default();
            return;
        };
        match body {
            LaneBody::Events(lane) => out.events(by, lane, on.rows),
            LaneBody::Packets(lane) => out.packets(by, lane),
            LaneBody::Icons(lane) if !matches!(lane.track.source, IconSource::Series { .. }) => out.icons(by, lane),
            LaneBody::Icons(_) | LaneBody::Series(_) | LaneBody::Heatmap(_) | LaneBody::Pictures(_) => {
                let Some(clock) = &self.clock else {
                    *out = Shading::default();
                    return;
                };
                let map = on.map.map(|m| LaneMap { map: m, axis_clock: on.axis_clock });
                out.stretches_of(by, on.axis, (clock, map));
            }
            LaneBody::Clips(_) | LaneBody::Empty | LaneBody::Failed(_) => *out = Shading::default(),
        }
    }

    /// What it says of the lane's body; none where the lane does not take it.
    pub(crate) fn of_body(&self) -> Option<&Shading> {
        self.taken().is_ok().then_some(&self.body)
    }

    /// What it says of the lane's icon row.
    pub(crate) fn of_icons(&self) -> Option<&Shading> {
        self.taken().is_ok().then_some(&self.icons)
    }

    /// What it says of stretch `i` laid out alone.
    pub(crate) fn of_piece(&self, i: usize) -> Option<&Shading> {
        self.pieces.get(i).filter(|_| self.taken().is_ok())
    }
}
