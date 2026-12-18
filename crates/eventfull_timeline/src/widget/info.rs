//! The i button on a lane's name and the info window it opens (TL-143): the track's full definition as a sheet the
//! layout writes (`eventfull_view::sheet`), with the host's note and what wrote the run shown.

use egui::{Align2, Color32, CursorIcon, Id, Painter, Pos2, Rect, RichText, Sense, Stroke, Ui, WidgetInfo, WidgetType, vec2};
use eventfull_store::LaneTrack;
use eventfull_store::Tracks;
use eventfull_view::sheet::Sheet;
use ve_theme::window::Window;

use super::heads::{LaneNote, LaneNotes};
use crate::card::Card;
use crate::theme::Theme;

/// A track's sheet as the layout wrote it, or why it was not written.
pub(super) type TrackSheet = (LaneTrack, Result<Sheet, String>);

/// The i button's size, in points: a ring this wide.
pub(super) const BUTTON_PX: f32 = 12.0;
/// Between an i button and its window when it opens, in points.
const WINDOW_GAP_PX: f32 = 8.0;
/// An info window's width when it opens, in points.
const WINDOW_WIDTH_PX: f32 = 380.0;

/// The info windows open, in the order opened, kept between frames.
#[derive(Debug, Default)]
pub(super) struct InfoWindows {
    open: Vec<LaneTrack>,
    /// Where each window first shows, by track: beside its button once the button is drawn.
    placed: Vec<(LaneTrack, Pos2)>,
    /// Where each window was shown last frame, by track.
    shown: Vec<(LaneTrack, Rect)>,
}

impl InfoWindows {
    /// The tracks whose windows are open.
    pub(super) fn open(&self) -> &[LaneTrack] {
        &self.open
    }

    /// Where the window of `track` was shown last frame; None when it was not shown.
    pub(super) fn rect(&self, track: LaneTrack) -> Option<Rect> {
        self.shown.iter().find(|(t, _)| *t == track).map(|(_, r)| *r)
    }

    /// Opens the window of `track`, or closes it when open.
    pub(super) fn toggle(&mut self, track: LaneTrack) {
        match self.open.iter().position(|t| *t == track) {
            Some(at) => {
                self.open.remove(at);
                self.placed.retain(|(t, _)| *t != track);
            }
            None => self.open.push(track),
        }
    }

    /// Takes clicks on the `buttons` drawn this frame, by track, and shows each open window with its sheet from
    /// `sheets` and the host's note from `notes`; a window closed by its cross closes.
    pub(super) fn frame(
        &mut self,
        ui: &Ui,
        (theme, tracks): (&Theme, &Tracks),
        buttons: &[(LaneTrack, Rect)],
        (sheets, notes): (&[TrackSheet], Option<&LaneNotes>),
    ) {
        for &(track, r) in buttons {
            let resp = ui.interact(r, ui.id().with(("eventfull-lane-info", track)), Sense::click());
            let name = tracks.get(track).map_or("", |f| f.display.as_str());
            resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, format!("info on {name}")));
            if resp.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }
            if resp.on_hover_text("The track's definition, runs and size").clicked() {
                self.toggle(track);
            }
        }
        // a track the catalogue dropped closes its window; before the first catalogue every window waits
        if tracks.version() > 0 {
            self.open.retain(|t| tracks.get(*t).is_some());
            self.placed.retain(|(t, _)| tracks.get(*t).is_some());
        }
        // first opened beside its button, never over it; a window waits for its button to be drawn
        for &(track, r) in buttons {
            if self.open.contains(&track) && !self.placed.iter().any(|(t, _)| *t == track) {
                self.placed.push((track, r.right_top() + vec2(WINDOW_GAP_PX, 0.0)));
            }
        }
        let mut closed = None;
        self.shown.clear();
        for &track in &self.open {
            let Some(facts) = tracks.get(track) else { continue };
            let Some(&(_, at)) = self.placed.iter().find(|(t, _)| *t == track) else {
                continue;
            };
            let mut keep = true;
            let shown = Window::new(facts.display.as_str())
                .id(Id::new(("eventfull-lane-info-window", track)))
                .default_pos(at)
                .open(&mut keep)
                .default_width(WINDOW_WIDTH_PX)
                .resizable(true)
                .collapsible(false)
                .scroll([false, true])
                .show(ui.ctx(), |ui| {
                    let note = notes.and_then(|n| n(facts));
                    body(ui, theme, sheets.iter().find(|(t, _)| *t == track).map(|(_, s)| s), note.as_ref());
                });
            if let Some(shown) = shown {
                self.shown.push((track, shown.response.rect));
            }
            if !keep {
                closed = Some(track);
            }
        }
        if let Some(t) = closed {
            self.toggle(t);
        }
    }
}

/// An info window's body: the layout's sheet, `None` while it is read, with the host's `note`: its line in place of the
/// sheet's, its rows under "Written by" and its own headings, its text after the sheet.
fn body(ui: &mut Ui, theme: &Theme, sheet: Option<&Result<Sheet, String>>, note: Option<&LaneNote>) {
    match sheet {
        Some(Ok(sheet)) => {
            let mut sheet = sheet.clone();
            // the window's title names the track
            sheet.title.clear();
            if let Some(note) = note {
                if let Some(line) = &note.line {
                    sheet.line.clone_from(line);
                }
                let groups = note.groups.iter().filter(|(_, rows)| !rows.is_empty()).map(|(g, rows)| (g.as_str(), rows));
                let host = core::iter::once(("Written by", &note.written_by)).chain(groups);
                for (group, rows) in host {
                    let g = sheet.group(group);
                    for (name, value) in rows {
                        g.row(name, value.clone());
                    }
                }
            }
            crate::card::sheet(ui, theme, &sheet);
            if let Some(note) = note.filter(|n| !n.text.is_empty()) {
                let mut card = Card::new(ui, theme);
                card.heading("Note");
                card.text(&note.text);
            }
        }
        Some(Err(e)) => {
            ui.label(RichText::new(format!("Not read: {e}")).color(theme.colors.error));
        }
        None => {
            ui.label(RichText::new("Reading…").color(theme.colors.ink3));
        }
    }
}

/// Paints the i button of a lane in the box `r` of its head: a ring with an `i`, dark while the pointer is over it or
/// its window is open.
pub(super) fn paint_button(painter: &Painter, theme: &Theme, r: Rect, lit: bool) {
    let hover = painter.ctx().pointer_hover_pos().is_some_and(|p| r.contains(p));
    let ink: Color32 = if hover || lit { theme.colors.ink } else { theme.colors.ink3 };
    let c = r.center();
    let line = theme.sizes.hairline_px;
    painter.circle_stroke(c, (BUTTON_PX - line) / 2.0, Stroke::new(line, ink));
    painter.text(c + vec2(0.0, 0.5), Align2::CENTER_CENTER, "i", theme.tick_font(), ink);
}

/// The box of a lane's i button in its head `rect`, its right edge `right`.
pub(super) fn button_rect(rect: Rect, right: f32) -> Rect {
    Rect::from_min_size(Pos2::new(right - BUTTON_PX, rect.top() + 6.0), vec2(BUTTON_PX, BUTTON_PX))
}
