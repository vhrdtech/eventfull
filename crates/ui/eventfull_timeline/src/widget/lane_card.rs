//! The card over a lane of values in the widget (TL-350): what the lane under the pointer says, with the names, the
//! colours and the cursor the widget knows.

use eventfull_store::LaneTrack;
use eventfull_time::Rounding;
use eventfull_view::arrange::{Arrangement, Hit};
use eventfull_view::lane_card::{LaneCard, LanePart, colour_rows};
use eventfull_view::series::SeriesLane;
use eventfull_view::{TimeAxis, ViewState};

use super::Timeline;
use crate::lane::layout::{LaneAsk, LaneBody};

/// What the pointer reads on a lane of values: its track and the card.
pub(super) type LanePointed = (LaneTrack, LaneCard);

impl Timeline {
    /// The card of the series, heat-map or histogram lane under the pointer at `hit`; None on another lane, on one of
    /// another clock and where the lane has no data.
    pub(super) fn lane_pointed(&self, a: &Arrangement, (view, axis): (&ViewState, &TimeAxis), hit: &Hit) -> Option<LanePointed> {
        let Hit::Lane { slot, along, across } = *hit else { return None };
        let s = a.slots.get(slot)?;
        if !self.lanes.groups.get(s.lane_group).is_none_or(|g| g.main) {
            return None;
        }
        let track = self.active_layer(s.track()?);
        let card = match self.shown.lanes.get(&track)? {
            LaneBody::Series(_) => self.series_card((s.track()?, track), across)?,
            LaneBody::Heatmap(lane) => {
                let ask = self.lane_ask(track)?;
                let (along, across) = (f64::from(along), f64::from(across - ask.at_px));
                let clock = view.clock();
                let tick = view.window().tick_at(clock, axis.offset_at(along), Rounding::NearestEven).ok()?;
                let card = lane.card((along, across), (f64::from(ask.across_px), self.request.orientation), (tick, clock))?;
                card.titled(self.name(track))
            }
            _ => return None,
        };
        Some((track, card.from_cursor(view.cursor_moment())))
    }

    /// The card of series lane `track` of `host`'s slot with the pointer `across` points across it: one card for every
    /// series track drawn there with it, in the order they are drawn.
    fn series_card(&self, (host, track): (LaneTrack, LaneTrack), across: f32) -> Option<LaneCard> {
        // the pointer's own track is the one the layout read it for
        self.request.pointed.filter(|(t, _)| *t == track)?;
        let layers = self.layers.get(&host).into_iter().flatten().map(|(t, _)| t);
        let mut parts: Vec<(LaneTrack, &SeriesLane, LanePart)> = std::iter::once(&host)
            .chain(layers)
            .filter(|t| **t == track || self.request.pointed_beside.contains(t))
            .filter_map(|t| {
                let (lane, across) = self.series_at(*t, across)?;
                let mut part = lane.card_part(self.name(*t), across)?;
                if let Some(hue) = self.colours.get(t) {
                    colour_rows(&mut part.rows, *hue, &lane.axes);
                }
                Some((*t, lane, part))
            })
            .collect();
        if parts.len() > 1 {
            return LaneCard::together(parts.into_iter().map(|(.., part)| part).collect());
        }
        let (t, lane, part) = parts.pop()?;
        Some(part.card.titled(&part.name).coloured(self.colours.get(&t).copied(), &lane.axes))
    }

    /// The series lane of `track` as drawn, and how far across it a point `across` its slot lies; None where it is not
    /// drawn there.
    fn series_at(&self, track: LaneTrack, across: f32) -> Option<(&SeriesLane, f64)> {
        let Some(LaneBody::Series(lane)) = self.shown.lanes.get(&track) else {
            return None;
        };
        let ask = self.lane_ask(track)?;
        let at = across - ask.at_px;
        (0.0..=ask.across_px).contains(&at).then_some((&**lane, f64::from(at)))
    }

    pub(super) fn lane_ask(&self, track: LaneTrack) -> Option<&LaneAsk> {
        self.request.lanes.iter().find(|l| l.track == track)
    }

    fn name(&self, track: LaneTrack) -> &str {
        self.shown.tracks.get(track).map_or("", |f| f.display.as_str())
    }
}
