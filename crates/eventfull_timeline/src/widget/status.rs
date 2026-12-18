//! A lane head's status light (TL-243): the most pressing state of its track as a small mark before its name, every
//! state in its tooltip, and the stretch a derived run being written has still to compute, drawn over its lane.
//!
//! The store's states come with each list ([DrawList::statuses](super::list::DrawList)); a host's, set with
//! [Timeline::set_lane_status], replace the store's of their kind ([LaneStatus::merge]). The marks read apart without
//! colour: a filled dot for live, a ring filling clockwise for computing, a cross for failed, an open ring for stale, a
//! dashed ring for unsaved and a tick for done.

use std::collections::BTreeMap;

use egui::epaint::PathShape;
use egui::{Color32, Painter, Pos2, Rect, Sense, Shape, Stroke, Ui, WidgetInfo, WidgetType, vec2};
use eventfull_store::LaneTrack;
use eventfull_time::Clock;
use eventfull_view::status::{LaneState, LaneStatus, Progress, StoreFacts};
use eventfull_view::{Orientation, TimeAxis};

use super::Timeline;
use crate::frame::{Frame, PixelGrid};
use crate::theme::Theme;

/// The light's box, in points: its mark is drawn inside it.
pub const LIGHT_PX: f32 = 10.0;
/// Between the light and the name, in points.
const LIGHT_GAP_PX: f32 = 4.0;
/// The width of the light's rings, in points.
const RING_PX: f32 = 1.5;
/// The dashes of an unsaved light's ring.
const DASHES: usize = 6;
/// Points on a computing light's arc for a whole turn.
const ARC_POINTS: usize = 32;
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
        paint_mark(painter, theme, rect, top);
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

/// Paints the mark of `state` in `r`.
fn paint_mark(painter: &Painter, theme: &Theme, r: Rect, state: &LaneState) {
    let c = &theme.colors;
    let (centre, radius) = (r.center(), r.width() / 2.0 - RING_PX / 2.0);
    let ring = |colour: Color32| Stroke::new(RING_PX, colour);
    match state {
        LaneState::Failed { .. } => {
            painter.circle_filled(centre, radius + RING_PX / 2.0, c.error);
            let d = radius * 0.5;
            let s = Stroke::new(RING_PX, c.on_accent);
            painter.line_segment([centre + vec2(-d, -d), centre + vec2(d, d)], s);
            painter.line_segment([centre + vec2(-d, d), centre + vec2(d, -d)], s);
        }
        LaneState::Computing { progress } => {
            painter.circle_stroke(centre, radius, ring(c.ink4));
            // the share done fills clockwise from the top; not known: a quarter, to say it is busy
            let f = progress.as_ref().map_or(0.25, Progress::fraction) as f32;
            if f > 0.0 {
                painter.add(pie(centre, radius + RING_PX / 2.0, f, c.accent));
            }
        }
        LaneState::Live => {
            painter.circle_filled(centre, radius + RING_PX / 2.0, c.accent);
        }
        LaneState::Stale { .. } => {
            painter.circle_stroke(centre, radius, ring(c.warn));
        }
        LaneState::Unsaved => {
            let step = core::f32::consts::TAU / DASHES as f32;
            for k in 0..DASHES {
                let a0 = k as f32 * step;
                painter.add(arc(centre, radius, (a0, a0 + step / 2.0), ring(c.unsaved)));
            }
        }
        LaneState::Done => {
            let d = radius * 0.7;
            let tick = [centre + vec2(-d, 0.0), centre + vec2(-d * 0.3, d * 0.7), centre + vec2(d, -d * 0.7)];
            painter.add(Shape::line(tick.to_vec(), Stroke::new(RING_PX, c.ink3)));
        }
    }
}

/// The point at `angle` from the top, clockwise, on the circle of `radius` round `centre`.
fn on_circle(centre: Pos2, radius: f32, angle: f32) -> Pos2 {
    centre + radius * vec2(angle.sin(), -angle.cos())
}

/// The points of the arc round `centre` from angle `a0` to `a1`, clockwise from the top.
fn arc_points(centre: Pos2, radius: f32, (a0, a1): (f32, f32)) -> Vec<Pos2> {
    let n = ((a1 - a0) / core::f32::consts::TAU * ARC_POINTS as f32).ceil().max(1.0) as usize;
    (0..=n).map(|k| on_circle(centre, radius, a0 + (a1 - a0) * k as f32 / n as f32)).collect()
}

/// The arc round `centre` from angle `a0` to `a1`, stroked.
fn arc(centre: Pos2, radius: f32, angles: (f32, f32), stroke: Stroke) -> Shape {
    Shape::line(arc_points(centre, radius, angles), stroke)
}

/// The share `f` of the disc round `centre`, filled clockwise from the top.
fn pie(centre: Pos2, radius: f32, f: f32, fill: Color32) -> Shape {
    if f >= 1.0 {
        return Shape::circle_filled(centre, radius, fill);
    }
    let mut points = vec![centre];
    points.extend(arc_points(centre, radius, (0.0, f * core::f32::consts::TAU)));
    // a share past half is not convex: two halves
    if f > 0.5 {
        let half = arc_points(centre, radius, (0.0, core::f32::consts::PI));
        let rest = arc_points(centre, radius, (core::f32::consts::PI, f * core::f32::consts::TAU));
        let first = std::iter::once(centre).chain(half).collect();
        let second = std::iter::once(centre).chain(rest).collect();
        return Shape::Vec(vec![
            Shape::Path(PathShape::convex_polygon(first, fill, Stroke::NONE)),
            Shape::Path(PathShape::convex_polygon(second, fill, Stroke::NONE)),
        ]);
    }
    Shape::Path(PathShape::convex_polygon(points, fill, Stroke::NONE))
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
