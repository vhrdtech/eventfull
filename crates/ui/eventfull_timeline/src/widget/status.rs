//! A lane head's status light (TL-243): the most pressing state of its track, every state in its card, and the
//! stretch a derived run being written has still to compute, drawn over its lane. The light itself is
//! [HeadState](crate::head::HeadState)'s.
//!
//! The store's states come with each list ([DrawList::statuses](super::list::DrawList)); a host's, set with
//! [Timeline::set_lane_status], replace the store's of their kind ([LaneStatus::merge]).

use std::borrow::Cow;
use std::collections::BTreeMap;

use egui::{CursorIcon, Painter, Pos2, Rect, Role, Sense, Stroke, Ui, WidgetInfo};
use eventfull_store::{LaneTrack, Tracks};
use eventfull_time::Clock;
use eventfull_view::card::Tone;
use eventfull_view::status::{LaneState, LaneStatus, Progress, StateKind, StoreFacts};
use eventfull_view::{GroupKeyOwned, Orientation, TimeAxis};
use ve_theme::menu::StateMark;

use super::expected::NO_DATA;
use super::head::MISSING_TIP;
use super::thing::{Lead, ThingCard};
use super::{LaneActionChosen, LaneActions, Timeline};
use crate::frame::{Frame, PixelGrid};
use crate::head::HeadState;
use crate::theme::Theme;

/// Room kept on each side of the pending stretch's word, in points.
const WORD_INSET_PX: f32 = 4.0;

/// A light painted this frame.
#[derive(Debug, Clone)]
pub(super) struct Painted {
    pub(super) track: LaneTrack,
    /// It is a folded group's, for `track` in it (TL-313).
    pub(super) group: bool,
    pub(super) rect: Rect,
    status: LaneStatus,
    /// What it stands for besides the status: a layer's data missing, a track not in the store yet, a group's lane.
    besides: Option<Cow<'static, str>>,
    /// The state it draws.
    state: Option<HeadState>,
}

impl Painted {
    /// Whether one of its states is stale.
    pub(super) fn stale(&self) -> bool {
        self.status.states.iter().any(|s| s.kind() == StateKind::Stale)
    }

    /// Its card: the most pressing state as the title, how far or why, then the lane's other states.
    pub(super) fn card(&self) -> ThingCard {
        let mut card = ThingCard {
            lead: self.state.map_or(Lead::None, Lead::Light),
            ..ThingCard::default()
        };
        let mut others = self.status.states.as_slice();
        match self.state {
            Some(HeadState::Missing) => {
                "Missing".clone_into(&mut card.title);
                card.text.push(sentence(MISSING_TIP));
            }
            Some(HeadState::NoData) | None => card.title = capital(NO_DATA),
            Some(_) => {
                if let Some((top, rest)) = others.split_first() {
                    others = rest;
                    card.title = capital(top.kind().word());
                    match (top, top.progress()) {
                        (_, Some(p)) => card.key = Some((format!("{} %", p.percent()), Tone::Plain)),
                        // the host's words and a track's name keep their letters
                        (LaneState::Failed { .. } | LaneState::Stale { .. } | LaneState::Waiting { .. }, None) => {
                            card.text.push(reason(top));
                        }
                        (_, None) => card.text.push(sentence(&reason(top))),
                    }
                }
            }
        }
        if self.state != Some(HeadState::Missing) && self.besides.as_deref() == Some(MISSING_TIP) {
            card.text.push(sentence(MISSING_TIP));
        }
        card.text.extend(others.iter().map(|s| sentence(&s.line())));
        card
    }
}

/// What `state`'s line says after its word.
fn reason(state: &LaneState) -> String {
    let line = state.line();
    line.split_once(": ").map_or_else(|| line.clone(), |(_, why)| why.to_owned())
}

/// `text` with its first letter a capital.
fn capital(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// `text` as a sentence.
fn sentence(text: &str) -> String {
    let text = capital(text);
    if text.ends_with('.') { text } else { format!("{text}.") }
}

/// The lanes of a folded group in their order, each with its state.
type GroupLanes = Vec<(LaneTrack, Option<HeadState>)>;

/// The host's states of lanes, and the lights painted this frame.
#[derive(Default)]
pub(super) struct Lights {
    host: BTreeMap<LaneTrack, LaneState>,
    painted: Vec<Painted>,
    /// The folded groups on screen.
    folded: Vec<(GroupKeyOwned, GroupLanes)>,
}

impl Lights {
    /// This frame's pass: last frame's lights let go.
    pub(super) fn pass(&mut self) {
        self.painted.clear();
        self.folded.clear();
    }

    /// The status of `track`'s lane: the store's `facts` merged with the host's state.
    pub(super) fn status(&self, track: LaneTrack, facts: Option<&StoreFacts>) -> LaneStatus {
        LaneStatus::merge(facts.map(StoreFacts::states).unwrap_or_default(), self.host.get(&track))
    }

    /// What the host says of the device `track` waits for; none for a track that waits for none.
    pub(super) fn waits(&self, track: LaneTrack) -> Option<String> {
        let state = self.host.get(&track)?;
        (state.kind() == StateKind::Waiting).then(|| capital(&reason(state)))
    }

    /// Records `track`'s light with `status`, painted in `rect`, and what it stands for besides.
    pub(super) fn painted(&mut self, track: LaneTrack, rect: Rect, (status, besides): (LaneStatus, Option<&'static str>)) {
        let state = match besides {
            Some(NO_DATA) => Some(HeadState::NoData),
            _ => HeadState::of(&status, besides == Some(MISSING_TIP)),
        };
        self.painted.push(Painted {
            track,
            group: false,
            rect,
            status,
            besides: besides.map(Cow::Borrowed),
            state,
        });
    }

    /// Records the `lanes` of the folded group `key`.
    pub(super) fn group_lanes(&mut self, key: GroupKeyOwned, lanes: GroupLanes) {
        self.folded.push((key, lanes));
    }

    /// The lanes of the folded group `key` with their states; none for a group open or off screen.
    pub(super) fn folded(&self, key: &GroupKeyOwned) -> Option<&[(LaneTrack, Option<HeadState>)]> {
        self.folded.iter().find(|(k, _)| k == key).map(|(_, lanes)| lanes.as_slice())
    }

    /// The light at `p`; of a strip's and the full head's beside it, the one there (TL-314).
    pub(super) fn at(&self, p: Pos2) -> Option<&Painted> {
        self.painted.iter().find(|l| l.rect.contains(p))
    }

    /// Records a folded group's light painted in `rect` for its lane of `track` with `status`, `state` as drawn, `lane`
    /// naming it.
    pub(super) fn group_painted(&mut self, track: LaneTrack, rect: Rect, (status, state, lane): (LaneStatus, HeadState, String)) {
        self.painted.push(Painted {
            track,
            group: true,
            rect,
            status,
            besides: Some(Cow::Owned(lane)),
            state: Some(state),
        });
    }

    /// The lights, named for assistive tools by the line of the most pressing state. A click on a stale lane's gives the
    /// entry of `actions` that computes it again, unless that says why it can't now (TL-338); [the card](super::thing)
    /// over it says which.
    pub(super) fn frame(&self, ui: &Ui, tracks: &Tracks, actions: Option<&LaneActions>) -> Option<LaneActionChosen> {
        let mut chosen = None;
        for (i, p) in self.painted.iter().enumerate() {
            // a strip's head and the full one open beside it each have the lane's light (TL-314)
            let twin = self.painted.iter().take(i).any(|q| (q.track, q.group) == (p.track, p.group));
            let again = actions
                .filter(|_| p.stale() && !p.group)
                .and_then(|f| f(tracks.track_of(p.track)).into_iter().find(|a| a.recompute && a.off.is_none()));
            let sense = if again.is_some() { Sense::click() } else { Sense::hover() };
            let resp = ui.interact(p.rect, ui.scope_id().with(("eventfull-lane-light", p.track, p.group, twin)), sense);
            let label = p.status.top().map(LaneState::line).or(p.besides.as_deref().map(str::to_owned)).unwrap_or_default();
            let of = if again.is_some() { Role::Button } else { Role::Label };
            resp.widget_info(|| WidgetInfo::labeled(of, true, &label));
            let Some(again) = again else { continue };
            if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                chosen = Some(LaneActionChosen { track: p.track, id: again.id });
            }
        }
        chosen
    }
}

/// The mark of `state` in the lane's menu; none for a wait, which the menu says in words.
pub(super) fn state_mark(state: &LaneState) -> Option<StateMark> {
    Some(match state {
        LaneState::Waiting { .. } => return None,
        LaneState::Failed { .. } => StateMark::Failed,
        // the colour of what is not current
        LaneState::LateLeft(_) => StateMark::Stale,
        LaneState::Computing { progress } => StateMark::Computing(progress.as_ref().map(|p| p.fraction() as f32)),
        LaneState::Live => StateMark::Live,
        LaneState::Stale { .. } => StateMark::Stale,
        LaneState::Unsaved => StateMark::Unsaved,
        LaneState::Done => StateMark::Done,
    })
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
    /// say, such as a job that failed and why, how far a job that writes nothing yet has come, or the device a recording
    /// waits for. It replaces the store's state of its kind; none leaves the store's alone.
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
