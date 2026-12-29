//! The unsaved mark on a lane's head (CORE-188): a track an unsaved run is put on, kept in RAM only, draws its
//! head's rail hatched, in place of a project's colour (TRK-22). Its tooltip says what that means; a click opens Save
//! and Discard.
//!
//! The mark changes nothing in the store: the choice is reported in the frame's
//! [TimelineResponse](super::TimelineResponse), and the host acts on it through its own commands. Save is
//! [Store::save_run]; Discard is [Store::discard_run], or the run's writer for a run the host still writes.

use std::collections::BTreeMap;

use egui::{Button, CursorIcon, Popup, PopupCloseBehavior, Rect, Role, Sense, Ui, WidgetInfo};
use eventfull_core::{RunId, TrackId};
use eventfull_store::{LaneTrack, Store};
use ve_theme::Tip;

/// The unsaved mark's tooltip, and the label it gives assistive tools.
pub const UNSAVED_TIP: &str = "not saved: kept in RAM, lost on close";
/// The label of the button that saves an unsaved run into the project's folder.
pub const SAVE_LABEL: &str = "Save";
/// The label of the button that discards an unsaved run.
pub const DISCARD_LABEL: &str = "Discard";

/// The width of the mark's place for the pointer, in points: the rail is thinner.
const GRAB_PX: f32 = 6.0;

/// What a click on an unsaved mark chose this frame (CORE-188): the host saves or discards the run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnsavedChosen {
    /// Save asked of the run: the host copies it into the project's folder ([Store::save_run]).
    SaveAsked(RunId),
    /// Discard asked of the run: the host lets it go ([Store::discard_run]), or through its writer
    /// ([StoreWriter::discard](eventfull_store::StoreWriter::discard)) for a run it still writes.
    DiscardAsked(RunId),
}

/// A mark painted this frame.
#[derive(Debug, Clone)]
struct Mark {
    track: LaneTrack,
    run: RunId,
    rect: Rect,
}

/// The tracks unsaved runs are put on, read each frame the store holds one, and the marks painted.
#[derive(Default)]
pub(super) struct Marks {
    tracks: BTreeMap<TrackId, RunId>,
    painted: Vec<Mark>,
}

impl Marks {
    /// This frame's tracks of `store`: none read while it holds no unsaved run.
    pub(super) fn pass(&mut self, store: &Store) {
        self.painted.clear();
        if store.has_unsaved() {
            self.tracks = store.unsaved_tracks();
        } else {
            self.tracks.clear();
        }
    }

    /// Whether an unsaved run is put on `track`.
    pub(super) fn has(&self, track: LaneTrack) -> bool {
        self.tracks.contains_key(&track.track)
    }

    /// Records `track`'s mark, the hatched `rail` of its head, if an unsaved run is put on it.
    pub(super) fn painted(&mut self, track: LaneTrack, rail: Rect) {
        if let Some(&run) = self.tracks.get(&track.track) {
            self.painted.push(Mark { track, run, rect: rail });
        }
    }

    /// Where `track`'s mark was painted last frame, and the run it marks.
    pub(super) fn of(&self, track: LaneTrack) -> Option<(Rect, RunId)> {
        self.painted.iter().find(|m| m.track == track).map(|m| (m.rect, m.run))
    }

    /// The marks' tooltips and clicks: a click opens Save and Discard; the one chosen.
    pub(super) fn frame(&self, ui: &Ui) -> Option<UnsavedChosen> {
        let mut chosen = None;
        for m in &self.painted {
            let resp = ui.interact(
                m.rect.with_max_x(m.rect.left() + GRAB_PX),
                ui.scope_id().with(("eventfull-unsaved-mark", m.track)),
                Sense::click(),
            );
            resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, UNSAVED_TIP));
            if resp.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }
            let tip = Tip::new("Unsaved").text(format!("{UNSAVED_TIP}. A click saves or discards it."));
            let resp = tip.show(resp);
            let picked = Popup::from_toggle_button_response(&resp)
                .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| actions(ui, m.run));
            if let Some(c) = picked.and_then(|r| r.inner) {
                ui.close();
                chosen = Some(c);
            }
        }
        chosen
    }
}

/// Save and Discard of unsaved run `run`: the one clicked.
fn actions(ui: &mut Ui, run: RunId) -> Option<UnsavedChosen> {
    crate::theme::compact(ui);
    ui.label(UNSAVED_TIP);
    let mut chosen = None;
    ui.horizontal(|ui| {
        let save = ui
            .add(Button::new(SAVE_LABEL))
            .on_hover_text("Copy the run into the project's folder: it is kept from now on.");
        if save.clicked() {
            chosen = Some(UnsavedChosen::SaveAsked(run));
        }
        let discard = ui.add(Button::new(DISCARD_LABEL)).on_hover_text("Let the run go now: nothing of it is kept.");
        if discard.clicked() {
            chosen = Some(UnsavedChosen::DiscardAsked(run));
        }
    });
    chosen
}
