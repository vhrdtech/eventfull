//! The model in the card over an orientation's lane (TL-390): the thing as it stands at the pointer, turning as the pointer
//! moves, and beside the playhead while a hand drags it.
//!
//! The list reads the turn at that tick as the lane's icons do. The model is the app's, drawn through
//! [ModelProvider](crate::models::ModelProvider); without one the card shows the three axes.

use egui::Ui;
use eventfull_core::TrackId;
use eventfull_orientation::{Fault, Pose};
use eventfull_store::{LaneTrack, TrackShape};
use eventfull_time::{Clock, FloatSecs};
use eventfull_view::arrange::{Arrangement, Hit, Slot};
use eventfull_view::lane_card::{LaneCard, LaneTime};
use eventfull_view::{Orientation, TimeAxis, ViewState};

use super::Timeline;
use super::hover::{Scene, Stand, Under};
use super::list::Request;
use super::list::turns::{TurnAsk, TurnAt};
use crate::lane::layout::LaneBody;
use crate::models::ModelProvider;
use crate::theme::Theme;
use crate::window;

/// The place among the turns asked for of the pointer's, and of the playhead's.
const POINTER: usize = 0;
const PLAYHEAD: usize = 1;

/// How a thing stands, for a card.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TurnCard {
    /// The track whose orientation it is.
    pub track: TrackId,
    /// The name of its model.
    pub model: String,
    /// Its turn, or why its numbers say none.
    pub pose: Result<Pose, Fault>,
    /// The clock of the card's time where the lane's group has one of its own; none for the view's.
    pub clock: Option<Box<Clock>>,
}

impl TurnCard {
    /// What is wrong with the numbers.
    pub(crate) fn why(&self) -> Option<String> {
        match &self.pose {
            Ok(pose) => pose.off.map(|off| off.to_string()),
            Err(fault) => Some(fault.to_string()),
        }
    }
}

/// How the thing of a lane stands at the pointer.
pub(super) struct TurnPointed {
    pub(super) track: LaneTrack,
    /// The card of its turn alone, for a lane that shows no values.
    pub(super) card: LaneCard,
    pub(super) turn: TurnCard,
    /// The pointer is on the lane's icons, not on its data.
    pub(super) on_icons: bool,
}

/// Whether `r` asks for the turn at the pointer.
pub(super) fn asks_pointer(r: &Request) -> bool {
    r.turned.get(POINTER).is_some_and(Option::is_some)
}

impl Timeline {
    /// The turns to read this frame: at the pointer over an orientation's lane, and at the playhead while a hand drags it, in
    /// the first such lane in sight.
    pub(super) fn turns_asked(&self, a: &Arrangement, view: &ViewState, pointer: Option<&Hit>) -> [Option<TurnAsk>; 2] {
        let mut asks = [None; 2];
        asks[POINTER] = pointer.and_then(|hit| {
            let Hit::Lane { slot, along, .. } = *hit else { return None };
            Some((self.turned_lane(a.slots.get(slot)?)?, TurnAt::Along(f64::from(along))))
        });
        asks[PLAYHEAD] = view.cursor().filter(|_| self.dragging_playhead).and_then(|tick| {
            let track = a.visible_slots().find_map(|(_, s)| self.turned_lane(s))?;
            Some((track, TurnAt::View(tick)))
        });
        asks
    }

    /// The track of `slot`'s lane the pointer reads, where it says an orientation and draws icons or a series.
    fn turned_lane(&self, slot: &Slot) -> Option<LaneTrack> {
        let host = slot.track()?;
        let track = self.active_layer(host);
        self.shown.words.get(&track)?.orientation.as_ref()?.icon.as_ref()?;
        let is_series = matches!(self.shown.tracks.get(track)?.kind, TrackShape::Series { .. });
        let has_icons = matches!(self.shown.lanes.get(&track), Some(LaneBody::Icons(_))) || self.shown.icon_rows.contains_key(&track);
        (is_series || has_icons).then_some(track)
    }

    /// How the thing stands where the turn `k` of the frame was asked; none where its track holds nothing.
    fn turn_read(&self, k: usize, view: &ViewState) -> Option<(LaneTrack, LaneCard, TurnCard)> {
        let ask = (*self.request.turned.get(k)?)?;
        let (track, _) = ask;
        let read = self.shown.turns.get(k)?.value(ask)?;
        let icon = self.shown.words.get(&track)?.orientation.as_ref()?.icon.as_ref()?;
        let turn = TurnCard {
            track: track.track,
            model: icon.model(&read.lane.track),
            pose: icon.pose(&read.value),
            clock: read.own.cloned().map(Box::new),
        };
        let card = LaneCard {
            title: self.shown.tracks.get(track)?.display.clone(),
            time: LaneTime::At(read.tick),
            ..LaneCard::default()
        };
        // the cursor counts the view's clock: no distance from it on another one
        let cursor = view.cursor_moment().filter(|_| read.own.is_none());
        Some((track, card.from_cursor(cursor), turn))
    }

    /// How the thing of the lane under the pointer at `hit` stands.
    pub(super) fn turn_pointed(&self, a: &Arrangement, view: &ViewState, hit: &Hit) -> Option<TurnPointed> {
        let Hit::Lane { slot, across, .. } = *hit else { return None };
        let (track, card, turn) = self.turn_read(POINTER, view)?;
        let host = a.slots.get(slot)?.track()?;
        let is_lane = matches!(self.shown.lanes.get(&track), Some(LaneBody::Icons(_)));
        let on_icons = is_lane || self.lane_ask(host).is_some_and(|l| across < l.icons_px);
        Some(TurnPointed { track, card, turn, on_icons })
    }

    /// The card beside the playhead while a hand drags it; `point` as the pointer's card takes it.
    pub(super) fn playhead_card(
        &mut self,
        (ui, theme): (&Ui, &Theme),
        (min, a, axis): (egui::Pos2, &Arrangement, &TimeAxis),
        view: &ViewState,
        models: Option<&mut dyn ModelProvider>,
    ) {
        let read = self.turn_read(PLAYHEAD, view).filter(|_| self.dragging_playhead && self.popup.rect().is_none());
        let place = read.as_ref().and_then(|(track, ..)| {
            let slot = a
                .visible_slots()
                .map(|(_, s)| s)
                .find(|s| s.track().is_some_and(|t| self.active_layer(t) == *track))?;
            let lane = window::rect(min, a.body_now(slot).intersect(&a.clip_of(slot)));
            let at = axis.offset_of_moment(view.clock(), view.cursor_moment()?).and_then(|s| axis.along_at(s))?;
            #[expect(clippy::cast_possible_truncation, reason = "a point on screen")]
            let along = at as f32;
            let at = match a.orientation {
                Orientation::Horizontal => egui::pos2(lane.left() + along, lane.center().y),
                Orientation::Vertical => egui::pos2(lane.center().x, lane.top() + along),
            };
            Some(((lane, a.orientation), at))
        });
        let (Some((track, card, turn)), Some((lane, at))) = (read, place) else {
            self.playhead_popup.put_away();
            return;
        };
        let scene = Scene {
            theme,
            clock: view.clock(),
            own: &self.shown.clocks,
            point: Some(FloatSecs::of(axis.s_per_px())),
            stand: Stand { visible: None, scroll: a.scroll.offset },
            gliding: false,
            moving: false,
        };
        let card_id = self.id.key("playhead-card");
        self.playhead_popup
            .stand_at((ui.ctx(), card_id, models), scene, (lane, at), &Under::Lane(track, &card, Some(&turn)));
    }

    /// Notes whether a hand drags the playhead: from the frame it `scrubbed` until every button is up.
    pub(super) fn note_playhead_drag(&mut self, ctx: &egui::Context, scrubbed: bool) {
        let is_down = ctx.input(|i| i.pointer.any_down());
        let was = self.dragging_playhead;
        self.dragging_playhead = is_down && (was || scrubbed);
        if self.dragging_playhead != was {
            // the next frame reads the turn there, or takes the card away
            ctx.request_repaint();
        }
    }
}
