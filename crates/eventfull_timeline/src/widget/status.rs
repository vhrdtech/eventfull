//! A lane head's status light (TL-243): the most pressing state of its track, every state in its tooltip, and the
//! stretch a derived run being written has still to compute, drawn over its lane. The light itself is
//! [HeadState](crate::head::HeadState)'s.
//!
//! The store's states come with each list ([DrawList::statuses](super::list::DrawList)); a host's, set with
//! [Timeline::set_lane_status], replace the store's of their kind ([LaneStatus::merge]).

use std::borrow::Cow;
use std::collections::BTreeMap;

use egui::{Painter, Rect, Sense, Stroke, Ui, WidgetInfo, WidgetType};
use eventfull_store::LaneTrack;
use eventfull_time::Clock;
use eventfull_view::status::{LaneState, LaneStatus, Progress, StateKind, StoreFacts};
use eventfull_view::{Orientation, TimeAxis};
use ve_theme::menu::{LinkButton, StateMark};

use super::{LaneActionChosen, LaneActions, Timeline};
use crate::frame::{Frame, PixelGrid};
use crate::theme::Theme;

/// Room kept on each side of the pending stretch's word, in points.
const WORD_INSET_PX: f32 = 4.0;

/// A light painted this frame.
#[derive(Debug, Clone)]
struct Painted {
    track: LaneTrack,
    /// It is a folded group's, for `track` in it (TL-313).
    group: bool,
    rect: Rect,
    status: LaneStatus,
    /// What it stands for besides the status: a layer's data missing, a track not in the store yet, a group's lane.
    besides: Option<Cow<'static, str>>,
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

    /// Records `track`'s light with `status`, painted in `rect`, and what it stands for besides.
    pub(super) fn painted(&mut self, track: LaneTrack, rect: Rect, (status, besides): (LaneStatus, Option<&'static str>)) {
        let besides = besides.map(Cow::Borrowed);
        self.painted.push(Painted { track, group: false, rect, status, besides });
    }

    /// Records a folded group's light painted in `rect` for its lane of `track` with `status`, `lane` naming it.
    pub(super) fn group_painted(&mut self, track: LaneTrack, rect: Rect, (status, lane): (LaneStatus, String)) {
        let besides = Some(Cow::Owned(lane));
        self.painted.push(Painted { track, group: true, rect, status, besides });
    }

    /// The lights' cards: each state's line, named for assistive tools by the most pressing one's. A stale lane's offers
    /// the entry of `actions` that computes it again, or says why it can't now (TL-338); gives it when clicked.
    pub(super) fn frame(&self, ui: &Ui, actions: Option<&LaneActions>) -> Option<LaneActionChosen> {
        let mut chosen = None;
        for (i, p) in self.painted.iter().enumerate() {
            // a strip's head and the full one open beside it each have the lane's light (TL-314)
            let twin = self.painted.iter().take(i).any(|q| (q.track, q.group) == (p.track, p.group));
            let mut tip = p.status.tip();
            if let Some(b) = &p.besides {
                if !tip.is_empty() {
                    tip.push('\n');
                }
                tip.push_str(b);
            }
            let resp = ui.interact(p.rect, ui.id().with(("eventfull-lane-light", p.track, p.group, twin)), Sense::hover());
            let label = p.status.top().map(LaneState::line).or(p.besides.as_deref().map(str::to_owned)).unwrap_or_default();
            resp.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, &label));
            let stale = p.status.states.iter().any(|s| s.kind() == StateKind::Stale);
            resp.on_hover_ui(|ui| {
                ui.label(tip);
                let again = actions.filter(|_| stale).and_then(|f| f(p.track).into_iter().find(|a| a.recompute));
                let Some(again) = again else { return };
                let button = LinkButton::new(again.label.as_str())
                    .tooltip(again.hover.as_str())
                    .disabled_because(again.off.as_deref());
                if ui.add(button).clicked() {
                    chosen = Some(LaneActionChosen { track: p.track, id: again.id });
                    ui.close();
                }
            });
        }
        chosen
    }
}

/// The mark of `state` in the lane's menu.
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
    painter.rect_filled(r, 0.0, c.wash);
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
        self.lights.painted.iter().find(|p| p.track == track && !p.group).map(|p| (p.rect, &p.status))
    }
}
