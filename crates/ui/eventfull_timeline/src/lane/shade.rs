//! What a lane's filter says of the lane as it is laid out (TL-387).

use std::sync::Arc;

use eventfull_store::Store;
use eventfull_time::{Clock, ClockMap};
use eventfull_view::events::{EventLayers, RowIndex};
use eventfull_view::filter::{FilterRefused, FilterState, FilteredItems, LATE_ITEMS_A_FRAME, LaneFilter, LaneParts, LateVerdicts, Shading};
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
    /// What the filter says of its late items (TL-388).
    late: LateVerdicts,
    /// Whether it looked at all of those.
    is_late_done: bool,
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
            late: LateVerdicts::default(),
            is_late_done: true,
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
        self.look();
    }

    /// Looks at some more of the late items, and counts.
    fn look(&mut self) {
        self.is_late_done = self.late.advance(&self.parts, &self.filter, LATE_ITEMS_A_FRAME);
        self.state = self.parts.state(&self.filter, &self.late);
    }

    /// Looks at some more of the late items where some are left; whether there are more yet: the next frame goes on.
    pub(crate) fn go_on(&mut self) -> bool {
        if !self.is_late_done && self.taken().is_ok() {
            self.look();
        }
        !self.is_late_done
    }

    /// Whether late items are left to look at.
    pub(crate) fn is_looking(&self) -> bool {
        !self.is_late_done
    }

    /// Whether the lane shows items.
    pub(crate) fn is_of_items(&self) -> bool {
        matches!(self.parts, LaneParts::Items(_))
    }

    /// The filter over the items of `layers`, those the lane was laid out from.
    pub(crate) fn items<'a, 'r>(&'a self, layers: EventLayers<'a, 'r>) -> FilteredItems<'a, 'r> {
        FilteredItems {
            layers,
            parts: &self.parts,
            filter: &self.filter,
            late: &self.late,
        }
    }

    /// The lane's parts and the filter, where the lane takes it.
    pub(crate) fn taken(&self) -> Result<(&LaneParts, &LaneFilter), FilterRefused> {
        match self.state {
            FilterState::Shown(_) => Ok((&self.parts, &self.filter)),
            FilterState::Refused(why) => Err(why),
        }
    }

    /// Reads the verdicts of `body`, drawn on `on` from `layers`, into `out`.
    pub(crate) fn shade(&self, body: &LaneBody, layers: EventLayers<'_, '_>, on: ShadeOn<'_>, out: &mut Shading) {
        let Ok(by) = self.taken() else {
            *out = Shading::default();
            return;
        };
        match body {
            LaneBody::Events(lane) => out.events(self.items(layers), lane, on.rows),
            LaneBody::Packets(lane) => out.packets(self.items(layers), lane),
            LaneBody::Icons(lane) if !matches!(lane.track.source, IconSource::Series { .. }) => out.icons(self.items(layers), lane),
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
