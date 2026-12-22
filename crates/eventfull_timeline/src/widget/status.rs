//! A lane head's status light (TL-243): the most pressing state of its track as a small mark before its name, every
//! state in its tooltip, and the stretch a derived run being written has still to compute, drawn over its lane.
//!
//! The store's states come with each list ([DrawList::statuses](super::list::DrawList)); a host's, set with
//! [Timeline::set_lane_status], replace the store's of their kind ([LaneStatus::merge]). The marks are
//! vhrd_egui's [StateMark], which read apart without colour.

use std::collections::BTreeMap;
use std::sync::Arc;

use egui::{Painter, Pos2, Rect, Sense, Stroke, Ui, WidgetInfo, WidgetType, vec2};
use eventfull_store::LaneTrack;
use eventfull_time::Clock;
use eventfull_view::status::{LaneState, LaneStatus, Progress, StoreFacts};
use eventfull_view::{Orientation, TimeAxis};
use ve_theme::Tokens;
use ve_theme::menu::StateMark;

use super::Timeline;
use crate::frame::{Frame, PixelGrid};
use crate::theme::Theme;

/// The light's box, in points: its mark is drawn inside it.
pub const LIGHT_PX: f32 = 10.0;
/// Between the light and the name, in points.
const LIGHT_GAP_PX: f32 = 4.0;
/// Room kept on each side of the pending stretch's word, in points.
const WORD_INSET_PX: f32 = 4.0;

/// A light painted this frame.
#[derive(Debug, Clone)]
struct Painted {
    track: LaneTrack,
    rect: Rect,
    status: LaneStatus,
}

/// The host's states of lanes, and the lights painted this frame.
#[derive(Default)]
pub(super) struct Lights {
    host: BTreeMap<LaneTrack, LaneState>,
    painted: Vec<Painted>,
}

impl Lights {
    /// This frame's pass: last frame's lights let go.
    pub(super) fn pass(&mut self) {
        self.painted.clear();
    }

    /// The status of `track`'s lane: the store's `facts` merged with the host's state.
    pub(super) fn status(&self, track: LaneTrack, facts: Option<&StoreFacts>) -> LaneStatus {
        LaneStatus::merge(facts.map(StoreFacts::states).unwrap_or_default(), self.host.get(&track))
    }

    /// Paints `track`'s light with `status` at `at`, the top left of its line in a head, if it has a state; the room it
    /// takes along the line, its gap to the name included.
    pub(super) fn paint(&mut self, painter: &Painter, theme: &Theme, (track, status): (LaneTrack, LaneStatus), at: Pos2) -> f32 {
        let Some(top) = status.top() else { return 0.0 };
        let line = theme.label_font().size;
        let rect = Rect::from_center_size(Pos2::new(at.x + LIGHT_PX / 2.0, at.y + line / 2.0), vec2(LIGHT_PX, LIGHT_PX));
        state_mark(top).paint(painter, &tokens(painter), rect);
        self.painted.push(Painted { track, rect, status });
        LIGHT_PX + LIGHT_GAP_PX
    }

    /// Where `track`'s light was painted this frame.
    pub(super) fn rect(&self, track: LaneTrack) -> Option<Rect> {
        self.painted.iter().find(|p| p.track == track).map(|p| p.rect)
    }

    /// The lights' tooltips: each state's line, named for assistive tools by the most pressing one's.
    pub(super) fn frame(&self, ui: &Ui) {
        for p in &self.painted {
            let tip = p.status.tip();
            let resp = ui.interact(p.rect, ui.id().with(("eventfull-lane-light", p.track)), Sense::hover());
            let label = p.status.top().map(LaneState::line).unwrap_or_default();
            resp.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, &label));
            resp.on_hover_text(tip);
        }
    }
}

/// The tokens the marks are painted with, of the context's light or dark theme.
fn tokens(painter: &Painter) -> Arc<Tokens> {
    Tokens::of(painter.ctx(), painter.ctx().theme())
}

/// The mark of `state`, the same in a head and in the lane's menu.
pub(super) fn state_mark(state: &LaneState) -> StateMark {
    match state {
        LaneState::Failed { .. } => StateMark::Failed,
        LaneState::Computing { progress } => StateMark::Computing(progress.as_ref().map(|p| p.fraction() as f32)),
        LaneState::Live => StateMark::Live,
        LaneState::Stale { .. } => StateMark::Stale,
        LaneState::Unsaved => StateMark::Unsaved,
        LaneState::Done => StateMark::Done,
    }
}

/// Paints the stretch `status`' computation has still to write over a lane `rect` along `axis` (TL-243): a stripe from
/// the run's edge to the end of what it reads, a hairline at the edge, and how far it has come where the word fits.
/// Only a run's progress on `view`, the axis' clock, has one.
pub(super) fn paint_pending(
    painter: &Painter,
    theme: &Theme,
    (rect, o): (Rect, Orientation),
    (axis, view): (&TimeAxis, &Clock),
    status: &LaneStatus,
) {
    let Some(LaneState::Computing { progress: Some(p @ Progress::Run(run)) }) = status.top() else {
        return;
    };
    if run.reads.clock != view.key() {
        return;
    }
    let Some(rest) = run.remaining() else { return };
    let Some((a, b)) = super::edit::span_along(axis, view, rest.start(), rest.end()) else {
        return;
    };
    let f = Frame { rect, o, k: 1.0, pixels: PixelGrid::POINTS };
    let r = f.rect(a, b, 0.0, f.thick()).intersect(painter.clip_rect());
    if !r.is_positive() {
        return;
    }
    let c = &theme.colors;
    painter.rect_filled(r, 0.0, c.accent_wash);
    let edge = f.rect(a, a, 0.0, f.thick());
    painter.line_segment([edge.min, edge.max], Stroke::new(theme.sizes.hairline_px.max(1.0), c.accent));
    let galley = painter.layout_no_wrap(format!("computing {} %", p.percent()), theme.tick_font(), c.ink3);
    let room = match o {
        Orientation::Horizontal => r.width(),
        Orientation::Vertical => r.height(),
    };
    if galley.size().x + 2.0 * WORD_INSET_PX <= room && galley.size().y <= r.height().min(r.width()) {
        painter.galley(r.center() - galley.size() / 2.0, galley, c.ink3);
    }
}

impl Timeline {
    /// Sets the host's state of `track`'s lane for its light (TL-243), from the next frame on: what the store cannot
    /// say, such as a job that failed and why, or how far a job that writes nothing yet has come. It replaces the
    /// store's state of its kind; none leaves the store's alone.
    pub fn set_lane_status(&mut self, track: impl Into<LaneTrack>, state: Option<LaneState>) {
        let track = track.into();
        match state {
            Some(s) => {
                self.lights.host.insert(track, s);
            }
            None => {
                self.lights.host.remove(&track);
            }
        }
    }

    /// Where `track`'s light was drawn last frame and what it said; none for a lane without one, or off screen.
    pub fn lane_light(&self, track: impl Into<LaneTrack>) -> Option<(Rect, &LaneStatus)> {
        let track = track.into();
        self.lights.painted.iter().find(|p| p.track == track).map(|p| (p.rect, &p.status))
    }
}
