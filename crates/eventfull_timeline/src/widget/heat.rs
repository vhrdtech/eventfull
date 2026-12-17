//! A heat-map lane in the widget (TL-223): its fixed axis in the lane's head beside a series' value axis, and what the
//! pointer reads on it for the hover card.

use egui::{Painter, Rect};
use eventfull_store::LaneTrack;
use eventfull_time::{Rounding, Tick};
use eventfull_view::arrange::{Arrangement, Hit};
use eventfull_view::heatmap::HeatmapLane;
use eventfull_view::series::SeriesLane;
use eventfull_view::{Orientation, TimeAxis, ViewState};

use super::Timeline;
use super::list::LaneBody;
use crate::series;
use crate::theme::Theme;

/// What the pointer reads on a heat-map lane: its track, the view's tick there and the hover card's lines.
pub(super) type HeatPointed = (LaneTrack, Tick, [String; 2]);

/// The axis a lane's head draws at its edge toward the lane: a series' values or a heat map's fixed axis.
#[derive(Clone, Copy)]
pub(super) enum HeadAxis<'a> {
    /// A series' value axis.
    Values(&'a SeriesLane),
    /// A heat map's fixed axis and its levels' range.
    Fixed(&'a HeatmapLane),
}

impl HeadAxis<'_> {
    /// How far in from the head's right edge the axis' texts reach with time along `o`: none with time down, where
    /// they lie along the head's bottom.
    pub(super) fn room(self, painter: &Painter, theme: &Theme, o: Orientation) -> f32 {
        match self {
            _ if o == Orientation::Vertical => 0.0,
            Self::Values(l) => series::value_axis_room(painter, theme, l),
            Self::Fixed(h) => crate::heatmap::axis_room(painter, theme, h),
        }
    }

    /// Draws the axis in `head`, a series' in `data`, the head's data row.
    pub(super) fn paint(self, painter: &Painter, (head, data): (Rect, Rect), o: Orientation, theme: &Theme) {
        match self {
            Self::Values(l) => series::paint_value_axis(painter, data, o, theme, l),
            Self::Fixed(h) => crate::heatmap::paint_axis(painter, head, o, theme, h),
        }
    }
}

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
