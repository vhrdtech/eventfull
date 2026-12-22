//! A heat-map lane in the widget (TL-223): what the pointer reads on it for the hover card.

use eventfull_store::LaneTrack;
use eventfull_time::{Rounding, Tick};
use eventfull_view::arrange::{Arrangement, Hit};
use eventfull_view::{TimeAxis, ViewState};

use super::Timeline;
use super::list::LaneBody;

/// What the pointer reads on a heat-map lane: its track, the view's tick there and the hover card's lines.
pub(super) type HeatPointed = (LaneTrack, Tick, [String; 2]);

impl Timeline {
    /// What the pointer at `hit` reads on a heat-map lane of the view's clock: its track, the view's tick there, and
    /// the card's lines: the fixed axis' coordinate and the level under it.
    pub(super) fn heat_pointed(&self, a: &Arrangement, (view, axis): (&ViewState, &TimeAxis), hit: &Hit) -> Option<HeatPointed> {
        let Hit::Lane { slot, along, across } = *hit else { return None };
        let s = a.slots.get(slot)?;
        if !self.lanes.groups.get(s.lane_group).is_none_or(|g| g.main) {
            return None;
        }
        let track = self.active_layer(s.track()?);
        let Some(LaneBody::Heatmap(lane)) = self.shown.lanes.get(&track) else {
            return None;
        };
        let ask = self.request.lanes.iter().find(|l| l.track == track)?;
        let across = f64::from(across - ask.at_px);
        let p = lane.pointed(f64::from(along), across, f64::from(ask.across_px), self.request.orientation)?;
        let tick = view.window().tick_at(view.clock(), axis.offset_at(f64::from(along)), Rounding::NearestEven).ok()?;
        Some((track, tick, [format!("{} {}", lane.name, p.coordinate), format!("level {}", p.level)]))
    }
}
