//! The inspector windows a timeline opens on its tracks (TL-328).

use egui::{Context, Rect};
use eventfull_store::LaneTrack;
use eventfull_time::Rounding;
use eventfull_view::ViewState;
use eventfull_view::arrange::{Arrangement, Slot};
use eventfull_view::inspect::section::Section;
use eventfull_view::status::{LaneState, LaneStatus};

use super::Timeline;
use crate::head::HeadState;
use crate::inspector::{self, InspectorAsk};
use crate::theme::Theme;

impl Timeline {
    /// Opens the inspector of `track` at `section`, in a window of its own; one open already goes there and comes to the
    /// front. Several tracks have theirs open side by side.
    pub fn inspect(&mut self, track: LaneTrack, section: Section) {
        self.inspector.open(track, section);
    }

    /// The tracks whose inspector is open and the section each shows, in the order opened.
    pub fn inspected(&self) -> impl Iterator<Item = (LaneTrack, Section)> + '_ {
        self.inspector.opened()
    }

    /// Where the inspector of `track` was drawn last frame, in the points of the window it is in; none while closed.
    pub fn inspector_rect(&self, track: LaneTrack) -> Option<Rect> {
        self.inspector.rect(track)
    }

    /// Draws the inspector windows, and does what a click in one asks: scrolls the lanes `a` places to a track, or puts
    /// the cursor of `view` at a time.
    pub(super) fn inspector_frame(&mut self, ctx: &Context, (theme, a): (&Theme, &Arrangement), view: &mut ViewState) {
        let slot = |t: LaneTrack| a.slots.iter().find(|s| s.tracks().contains(&t));
        let shown = inspector::Shown {
            theme,
            store: &self.store,
            tracks: &self.shown.tracks,
            colour: &|t| self.colours.get(&t).map_or(theme.colors.ink3, |hue| theme.colors.lane(hue.colour)),
            state: &|t| {
                let mut status = self.lights.status(t, self.shown.statuses.get(&t));
                // the lights read the lanes in sight alone; whether a run is written stands in the catalogue
                if status.states.is_empty() && self.shown.tracks.get(t).is_some_and(|f| f.live) {
                    status = LaneStatus { states: vec![LaneState::Live] };
                }
                Some((HeadState::of(&status, false)?, status.top()?.line()))
            },
            in_lanes: &|t| slot(t).is_some(),
        };
        match self.inspector.show(ctx, &shown) {
            // a pinned lane is always in sight
            Some(InspectorAsk::Lane(t)) => {
                if let Some(at) = slot(t).filter(|s: &&Slot| !s.pinned).map(|s| s.across0) {
                    self.set_lane_scroll(at);
                }
            }
            Some(InspectorAsk::At(clock, tick)) => {
                let route = self.shown.tracks.clock_graph().route(clock, view.clock().key());
                let there = route.ok().and_then(|r| r.map.segment_at(tick)?.map(tick, Rounding::NearestEven));
                // a clock nothing maps to the view's has no place in it: its lanes are not drawn either
                if let Some(tick) = there {
                    view.go_to(tick).ok();
                }
            }
            Some(InspectorAsk::Open(..)) | None => return,
        }
        ctx.request_repaint();
    }
}
