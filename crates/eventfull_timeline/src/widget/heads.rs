//! The lane heads' own input: a host's note on a track's lane, shown while the pointer rests on its name (TL-134).

use egui::{Pos2, Rect, RichText, Sense, Ui, WidgetInfo, WidgetType};
use eventfull_core::TrackId;
use eventfull_store::{TrackFacts, Tracks};
use eventfull_view::arrange::Arrangement;

use crate::theme::Theme;
use crate::window;

/// What a host says of a track's lane, shown while the pointer rests on the lane's name (TL-134); none: no note.
pub type LaneNotes = Box<dyn Fn(&TrackFacts) -> Option<String>>;

/// The heads of the track lanes on screen, kept between frames.
#[derive(Default)]
pub(super) struct Heads {
    /// Where each head was last frame.
    pub(super) rects: Vec<(TrackId, Rect)>,
}

impl Heads {
    /// Takes the pointer over the heads of `a` drawn at `origin`: a note on the hovered name from `notes`.
    pub(super) fn frame(
        &mut self,
        ui: &Ui,
        (origin, a): (Pos2, &Arrangement),
        (theme, tracks, notes): (&Theme, &Tracks, Option<&LaneNotes>),
    ) {
        self.rects.clear();
        let area = window::rect(origin, a.heads);
        for (_, slot) in a.visible_slots() {
            let Some(track) = slot.track() else { continue };
            let head = window::rect(origin, slot.head);
            self.rects.push((track, head));
            let shown = head.intersect(area);
            if shown.is_positive() {
                note(ui, (theme, shown), (track, tracks.get(track)), notes);
            }
        }
    }
}

/// The head of `track` named for assistive tools, with the host's note on it while the pointer rests there.
fn note(ui: &Ui, (theme, shown): (&Theme, Rect), (track, facts): (TrackId, Option<&TrackFacts>), notes: Option<&LaneNotes>) {
    let name = facts.map_or("", |f| f.display.as_str());
    let resp = ui.interact(shown, ui.id().with(("eventfull-lane-head", track.0)), Sense::hover());
    resp.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, name));
    if !resp.hovered() {
        return;
    }
    let Some(text) = facts.zip(notes).and_then(|(f, notes)| notes(f)) else {
        return;
    };
    resp.on_hover_ui(|ui| {
        ui.label(RichText::new(name).font(theme.label_font()).strong().color(theme.colors.ink));
        ui.label(RichText::new(text).font(theme.tick_font()).color(theme.colors.ink2));
    });
}
