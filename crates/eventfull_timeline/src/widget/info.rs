//! The i button on a lane's name and the info window it opens (TL-143): the track's full definition as a sheet the
//! layout writes (`eventfull_view::sheet`), with the host's note and what wrote the run shown; a view lane's id, the
//! tracks it shows and what it says of itself (TL-202).

use egui::{Align2, Color32, CursorIcon, Painter, Pos2, Rect, RichText, Sense, Stroke, Ui, WidgetInfo, WidgetType, vec2};
use eventfull_store::LaneTrack;
use eventfull_store::Tracks;
use eventfull_view::sheet::Sheet;
use ve_theme::window::Window;

use super::heads::{LaneNote, LaneNotes};
use super::lane_id::LaneId;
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

/// The info windows open, in the order opened, kept between frames, by lane: a track's or a view's (TL-202).
#[derive(Debug, Default)]
pub(super) struct InfoWindows {
    open: Vec<LaneId>,
    /// Where each window first shows: beside its button once the button is drawn.
    placed: Vec<(LaneId, Pos2)>,
    /// Where each window was shown last frame.
    shown: Vec<(LaneId, Rect)>,
}

/// What the info windows show of the lanes: their sheets and the host's notes for track lanes, and for view lanes
/// what each was measured as and what it says of itself (TL-214).
pub(super) struct Shown<'a> {
    pub(super) sheets: &'a [TrackSheet],
    pub(super) notes: Option<&'a LaneNotes>,
    pub(super) views: &'a [super::views::Measured],
    pub(super) tip: &'a dyn Fn(&str, &mut Ui),
}

impl InfoWindows {
    /// The lanes whose windows are open.
    pub(super) fn open(&self) -> &[LaneId] {
        &self.open
    }

    /// Where the window of `lane` was shown last frame; None when it was not shown.
    pub(super) fn rect(&self, lane: &LaneId) -> Option<Rect> {
        self.shown.iter().find(|(k, _)| k == lane).map(|(_, r)| *r)
    }

    /// Opens the window of `lane`, or closes it when open.
    pub(super) fn toggle(&mut self, lane: &LaneId) {
        match self.open.iter().position(|k| k == lane) {
            Some(at) => {
                self.open.remove(at);
                self.placed.retain(|(k, _)| k != lane);
            }
            None => self.open.push(lane.clone()),
        }
    }

    /// Takes clicks on the i `buttons` drawn this frame, by lane, and shows each open window: a track's sheet with
    /// the host's note, a view's id, its tracks and what it says of itself. A window closed by its cross closes, and so
    /// does one whose lane is gone.
    pub(super) fn frame(&mut self, ui: &Ui, (theme, tracks): (&Theme, &Tracks), buttons: &[(LaneId, Rect)], shown: &Shown<'_>) {
        let measured = |id: &str| shown.views.iter().find(|m| m.id == id);
        let title = |lane: &LaneId| match lane {
            LaneId::Track(t) => tracks.get(*t).map(|f| f.display.clone()),
            LaneId::View(id) => measured(id).map(|m| m.name.clone()),
        };
        for (lane, r) in buttons {
            let resp = ui.interact(*r, ui.id().with(lane.key("eventfull-lane-info")), Sense::click());
            let name = title(lane).unwrap_or_default();
            resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, format!("info on {name}")));
            if resp.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }
            if resp.on_hover_text("What the lane shows and where it comes from").clicked() {
                self.toggle(lane);
            }
        }
        // a lane gone closes its window; before the first catalogue every track's window waits
        let catalogued = tracks.version() > 0;
        let here = |lane: &LaneId| match lane {
            LaneId::Track(t) => !catalogued || tracks.get(*t).is_some(),
            LaneId::View(id) => measured(id).is_some(),
        };
        self.open.retain(here);
        self.placed.retain(|(k, _)| here(k));
        // first opened beside its button, never over it; a window waits for its button to be drawn
        for (lane, r) in buttons {
            if self.open.contains(lane) && !self.placed.iter().any(|(k, _)| k == lane) {
                self.placed.push((lane.clone(), r.right_top() + vec2(WINDOW_GAP_PX, 0.0)));
            }
        }
        let mut closed = None;
        self.shown.clear();
        for lane in &self.open {
            let Some(name) = title(lane) else { continue };
            let Some(&(_, at)) = self.placed.iter().find(|(k, _)| k == lane) else {
                continue;
            };
            let mut keep = true;
            let window = Window::new(name.as_str())
                .id(ui.id().with(lane.key("eventfull-lane-info-window")))
                .default_pos(at)
                .open(&mut keep)
                .default_width(WINDOW_WIDTH_PX)
                .resizable(true)
                .collapsible(false)
                .scroll([false, true])
                .show(ui.ctx(), |ui| match lane {
                    LaneId::Track(track) => {
                        let note = tracks.get(*track).and_then(|f| shown.notes.and_then(|n| n(f)));
                        body(ui, theme, shown.sheets.iter().find(|(t, _)| t == track).map(|(_, s)| s), note.as_ref());
                    }
                    LaneId::View(id) => {
                        if let Some(m) = measured(id) {
                            view_body(ui, theme, (m, tracks));
                        }
                        (shown.tip)(id, ui);
                    }
                });
            if let Some(window) = window {
                self.shown.push((lane.clone(), window.response.rect));
            }
            if !keep {
                closed = Some(lane.clone());
            }
        }
        if let Some(k) = closed {
            self.toggle(&k);
        }
    }
}

/// A view lane's info window above what the view says of itself: its id, and the tracks it shows.
fn view_body(ui: &mut Ui, theme: &Theme, (m, tracks): (&super::views::Measured, &Tracks)) {
    let mut card = Card::new(ui, theme);
    card.text(&format!("A view lane: {}", m.id));
    if m.sources.is_empty() {
        card.text("It shows no track of the project.");
        return;
    }
    card.heading("Tracks it shows");
    for t in &m.sources {
        card.text(tracks.get(*t).map_or("(not in the catalogue)", |f| f.display.as_str()));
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
