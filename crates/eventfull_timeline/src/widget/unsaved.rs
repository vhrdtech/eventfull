//! The unsaved mark on a lane's head (CORE-188): a track an unsaved run is put on, kept in RAM only, draws a hatched
//! band at its head's near edge, after a project's band (TRK-22). Its tooltip says what that means; a click opens Save
//! and Discard.
//!
//! Save copies the run into the project's folder ([Store::save_run]); Discard lets it go ([Store::discard_run]). A run
//! this process still writes is discarded through its writer only: Discard then asks the host
//! ([UnsavedChosen::DiscardAsked]), which holds the writer. Each choice is reported in the frame's
//! [TimelineResponse](super::TimelineResponse).

use std::collections::BTreeMap;
use std::sync::Arc;

use egui::{Button, CursorIcon, Painter, Popup, PopupCloseBehavior, Pos2, Rect, Sense, Stroke, Ui, WidgetInfo, WidgetType, vec2};
use eventfull_core::{RunId, TrackId};
use eventfull_store::{Attached, LaneTrack, Store, StoreError};

use crate::theme::Theme;

/// The unsaved mark's tooltip, and the label it gives assistive tools.
pub const UNSAVED_TIP: &str = "not saved: kept in RAM, lost on close";
/// The label of the button that saves an unsaved run into the project's folder.
pub const SAVE_LABEL: &str = "Save";
/// The label of the button that discards an unsaved run.
pub const DISCARD_LABEL: &str = "Discard";

/// The points between the hatch's stripes, along the head.
const STRIPE_STEP_PX: f32 = 4.0;

/// What a click on an unsaved mark chose this frame (CORE-188).
#[derive(Debug, Clone)]
pub enum UnsavedChosen {
    /// The run saved, as [Store::save_run] took it.
    Saved(Attached),
    /// The run discarded.
    Discarded(RunId),
    /// Discard asked of a run this process still writes: the host discards it through its writer
    /// ([StoreWriter::discard](eventfull_store::StoreWriter::discard)).
    DiscardAsked(RunId),
    /// The store refused to save or discard the run, and why.
    Refused(RunId, Arc<StoreError>),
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

    /// Paints `track`'s mark at `x` from the head `rect`'s near edge, if an unsaved run is put on it; its width.
    pub(super) fn paint(&mut self, painter: &Painter, theme: &Theme, track: LaneTrack, rect: Rect, x: f32) -> f32 {
        let Some(&run) = self.tracks.get(&track.track) else { return 0.0 };
        let width = theme.sizes.unsaved_band_px;
        let band = Rect::from_min_size(rect.left_top() + vec2(x, 0.0), vec2(width, rect.height()));
        painter.rect_filled(band, 0.0, theme.colors.warn_bg);
        let hatch = painter.with_clip_rect(band.intersect(painter.clip_rect()));
        let stroke = Stroke::new(theme.sizes.hairline_px.max(1.0), theme.colors.warn);
        // stripes rising to the right, from below the band's foot to its top
        let mut y = band.top();
        while y < band.bottom() + width {
            hatch.line_segment([Pos2::new(band.left(), y), Pos2::new(band.right(), y - width)], stroke);
            y += STRIPE_STEP_PX;
        }
        self.painted.push(Mark { track, run, rect: band });
        width
    }

    /// Where `track`'s mark was painted last frame, and the run it marks.
    pub(super) fn of(&self, track: LaneTrack) -> Option<(Rect, RunId)> {
        self.painted.iter().find(|m| m.track == track).map(|m| (m.rect, m.run))
    }

    /// The marks' tooltips and clicks: a click opens Save and Discard; the one chosen, done on `store`.
    pub(super) fn frame(&self, ui: &Ui, store: &Store) -> Option<UnsavedChosen> {
        let mut chosen = None;
        for m in &self.painted {
            let resp = ui.interact(m.rect, ui.id().with(("eventfull-unsaved-mark", m.track)), Sense::click());
            resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, UNSAVED_TIP));
            if resp.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }
            let resp = resp.on_hover_text(format!("{UNSAVED_TIP}\nA click saves or discards it."));
            let picked = Popup::from_toggle_button_response(&resp)
                .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| actions(ui, store, m.run));
            if let Some(c) = picked.and_then(|r| r.inner) {
                ui.close();
                chosen = Some(c);
            }
        }
        chosen
    }
}

/// Save and Discard of unsaved run `run`, the one clicked done on `store`.
fn actions(ui: &mut Ui, store: &Store, run: RunId) -> Option<UnsavedChosen> {
    ui.label(UNSAVED_TIP);
    let mut chosen = None;
    ui.horizontal(|ui| {
        let save = ui
            .add(Button::new(SAVE_LABEL))
            .on_hover_text("Copy the run into the project's folder: it is kept from now on.");
        if save.clicked() {
            chosen = Some(match store.save_run(run) {
                Ok(attached) => UnsavedChosen::Saved(attached),
                Err(e) => UnsavedChosen::Refused(run, Arc::new(e)),
            });
        }
        let discard = ui.add(Button::new(DISCARD_LABEL)).on_hover_text("Let the run go now: nothing of it is kept.");
        if discard.clicked() {
            chosen = Some(if store.is_written(run) {
                UnsavedChosen::DiscardAsked(run)
            } else {
                match store.discard_run(run) {
                    Ok(()) => UnsavedChosen::Discarded(run),
                    Err(e) => UnsavedChosen::Refused(run, Arc::new(e)),
                }
            });
        }
    });
    chosen
}
