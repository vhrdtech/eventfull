//! The inspector windows a timeline opens on its tracks (TL-328).

use std::sync::Arc;

use egui::{Context, Rect};
use eventfull_core::RunId;
use eventfull_store::{LaneTrack, LayerPlace};
use eventfull_time::{ClockKey, Moment, Tick};
use eventfull_view::ViewState;
use eventfull_view::arrange::{Arrangement, Slot};
use eventfull_view::inspect::section::Section;

use super::{Timeline, info_read};
use crate::head::HeadState;
use crate::inspector;
use crate::theme::Theme;

impl Timeline {
    /// Opens the inspector of `track` at `section`, in a window of its own; one open already goes there and comes to the
    /// front. Several tracks have theirs open side by side.
    pub fn inspect(&mut self, track: LaneTrack, section: Section) {
        // a graph is of its track's items: the inspector is the track's
        self.inspector.open(self.shown.tracks.track_of(track), section);
    }

    /// The tracks whose inspector is open and the section each shows, in the order opened.
    pub fn inspected(&self) -> impl Iterator<Item = (LaneTrack, Section)> + '_ {
        self.inspector.opened()
    }

    /// Where the inspector of `track` was drawn last frame, in the points of the window it is in; none while closed.
    pub fn inspector_rect(&self, track: LaneTrack) -> Option<Rect> {
        self.inspector.rect(track)
    }

    /// Draws the inspector windows, scrolls the lanes `a` places to the track asked for in one, and moves the cursor of
    /// `view` where one asks, with the view where the time is out of sight. Whether it moved the cursor.
    pub(super) fn inspector_frame(&mut self, ctx: &Context, theme: &Theme, (a, view): (&Arrangement, &mut ViewState)) -> bool {
        let slot = |t: LaneTrack| a.slots.iter().find(|s| s.tracks().contains(&t));
        let shown = inspector::Shown {
            theme,
            store: &self.store,
            tracks: &self.shown.tracks,
            colour: &|t| self.colours.get(&t).map_or(theme.colors.ink3, |hue| theme.colors.lane(hue.colour)),
            state: &|t| {
                let status = self.lights.status(self.shown.tracks.track_of(t), self.shown.statuses.get(&t));
                Some((HeadState::of(&status, false)?, status.top()?.line()))
            },
            from: info_read::From {
                store: &self.store,
                tracks: &self.shown.tracks,
                decoders: &self.request.decoders,
                lineage: self.links.lineage(),
                font: &self.request.font.0,
                changes: self.list_layout.changes(),
            },
            hue: &|t| self.colours.get(&t).copied(),
            notes: self.notes.as_ref(),
            in_lanes: &|t| slot(t).is_some(),
        };
        let asked = self.inspector.show(ctx, &shown);
        // a pinned lane is always in sight
        if let Some(at) = asked.lane.and_then(slot).filter(|s: &&Slot| !s.pinned).map(|s| s.across0) {
            self.set_lane_scroll(at);
            ctx.request_repaint();
        }
        let Some(to) = asked.cursor.and_then(|at| self.moment_on_clock(at, view.clock().key())) else {
            return false;
        };
        if view.visible().is_ok_and(|seen| seen.contains(to.floor())) {
            view.set_cursor_moment(Some(to));
        } else if view.go_to_moment(to).is_err() {
            return false;
        }
        ctx.request_repaint();
        true
    }

    /// The exact place of `tick` of the clock `from`, of the data of `run`, on the clock `to` (TL-396); None as
    /// [Self::on_clock].
    fn moment_on_clock(&self, (run, from, tick): (RunId, ClockKey, Tick), to: ClockKey) -> Option<Moment> {
        if from == to {
            return Some(Moment::at(tick));
        }
        let route = self.shown.tracks.clock_graph().route_for(run, from, to).ok()?;
        route.map.convert_moment(from, Moment::at(tick)).ok().map(|m| m.moment)
    }

    /// `tick` of the clock `from`, of the data of `run`, on the clock `to`; None where no map leads there or none holds
    /// the tick.
    pub(super) fn on_clock(&self, (run, from, tick): (RunId, ClockKey, Tick), to: ClockKey) -> Option<Tick> {
        if from == to {
            return Some(tick);
        }
        let route = self.shown.tracks.clock_graph().route_for(run, from, to).ok()?;
        LayerPlace::new(Arc::new(route.map)).start(tick.0).map(Tick)
    }
}
