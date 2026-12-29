//! The i button on a lane's name and the info window it opens (TL-143): the track's overview (TL-328),
//! with the host's note and what wrote the run shown; a view lane's id, the tracks it shows and what it says of itself
//! (TL-202). A line of the overview opens the track's inspector at its section.

use std::collections::BTreeMap;

use egui::{CursorIcon, Pos2, Rect, RichText, Role, Sense, Ui, WidgetInfo, vec2};
use eventfull_store::{LaneTrack, Tracks};
use eventfull_view::colour::LaneHue;
use eventfull_view::inspect::overview::Overview;
use eventfull_view::inspect::section::Section;
use ve_theme::Tip;
use ve_theme::window::Window;

use super::heads::LaneNotes;
use super::info_card::{self, Of, Place};
use super::info_read::{Again, From, InfoReader, PICTURE_PX};
use super::lane_id::LaneId;
use crate::card::Card;
use crate::inspector::read::Reading;
use crate::kept::Kept;
use crate::theme::Theme;

/// Between an i button and its window when it opens, in points.
const WINDOW_GAP_PX: f32 = 8.0;

/// The info windows open, in the order opened, kept between frames, by lane: a track's or a view's (TL-202).
#[derive(Debug, Default)]
pub(super) struct InfoWindows {
    open: Vec<LaneId>,
    /// Where each window first shows: beside its button once the button is drawn.
    placed: Vec<(LaneId, Pos2)>,
    /// Where each window was shown last frame.
    shown: Vec<(LaneId, Rect)>,
    /// What each track's window reads.
    readers: BTreeMap<LaneTrack, InfoReader>,
    /// The heat maps' textures.
    kept: Kept,
}

/// What the info windows were asked this frame.
#[derive(Debug, Default)]
pub(super) struct Asked {
    /// The lane whose i button the keyboard is on.
    pub(super) focused: Option<LaneId>,
    /// The track to open in its inspector, and at which section.
    pub(super) inspect: Option<(LaneTrack, Section)>,
}

/// What the info windows show of the lanes: what track lanes are read from, the host's notes on them, and for view lanes
/// what each was measured as and what it says of itself (TL-214).
pub(super) struct Shown<'a> {
    pub(super) from: From<'a>,
    pub(super) colour: &'a dyn Fn(LaneTrack) -> Option<LaneHue>,
    pub(super) notes: Option<&'a LaneNotes>,
    /// What the host says of the device a track waits for.
    pub(super) waits: &'a dyn Fn(LaneTrack) -> Option<String>,
    pub(super) views: &'a [super::views::Measured],
    pub(super) tip: &'a dyn Fn(&str, &mut Ui),
}

impl InfoWindows {
    /// Lets go of the textures and the times of the egui context the windows were drawn in.
    pub(super) fn moved(&mut self) {
        self.kept.clear();
        self.readers.values_mut().for_each(InfoReader::moved);
    }

    /// The lanes whose windows are open.
    pub(super) fn open(&self) -> &[LaneId] {
        &self.open
    }

    /// Where the window of `lane` was shown last frame; None when it was not shown.
    pub(super) fn rect(&self, lane: &LaneId) -> Option<Rect> {
        self.shown.iter().find(|(k, _)| k == lane).map(|(_, r)| *r)
    }

    /// The overview of `track`'s open window, as last read.
    pub(super) fn overview(&self, track: LaneTrack) -> Option<&Overview> {
        Some(&self.readers.get(&track)?.reading().ready()?.overview)
    }

    /// Whether a window waits for a read of the store.
    pub(super) fn is_reading(&self) -> bool {
        self.readers.values().any(InfoReader::is_reading)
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

    /// Takes clicks on the i `buttons` of this frame, by lane, and shows each open window: a track's overview
    /// with the host's note, a view's id, its tracks and what it says of itself. A window closed by its cross closes, and so
    /// does one whose lane is gone. Gives the button the keyboard is on and the section a click asks for.
    pub(super) fn frame(&mut self, ui: &Ui, (theme, tracks): (&Theme, &Tracks), buttons: &[(LaneId, Rect)], shown: &Shown<'_>) -> Asked {
        let measured = |id: &str| shown.views.iter().find(|m| m.id == id);
        let title = |lane: &LaneId| match lane {
            LaneId::Track(t) => tracks.get(*t).map(|f| f.display.clone()),
            LaneId::View(id) => measured(id).map(|m| m.name.clone()),
        };
        let mut asked = Asked::default();
        for (lane, r) in buttons {
            let resp = ui.interact(*r, ui.scope_id().with(lane.key("eventfull-lane-info")), Sense::click());
            let name = title(lane).unwrap_or_default();
            resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("info on {name}")));
            if resp.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }
            if resp.has_focus() {
                asked.focused = Some(lane.clone());
            }
            let tip = Tip::new("What this lane shows").text("Its track, source, clock, settings and sizes.");
            if tip.show(resp).clicked() {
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
        let open = &self.open;
        self.readers.retain(|t, _| open.contains(&LaneId::Track(*t)));
        let readers = &self.readers;
        self.kept.retain(|t| readers.contains_key(&t));
        let mut closed = None;
        self.shown.clear();
        for lane in &self.open {
            let Some(name) = title(lane) else { continue };
            let Some(&(_, at)) = self.placed.iter().find(|(k, _)| k == lane) else {
                continue;
            };
            let mut keep = true;
            let window = Window::new(name.as_str())
                .id(ui.scope_id().with(lane.key("eventfull-lane-info-window")))
                .default_pos(at)
                .open(&mut keep)
                .default_width(PICTURE_PX.0)
                .resizable(false)
                .collapsible(false)
                .scroll([false, true])
                .show(ui.ctx(), |ui| {
                    crate::theme::compact(ui);
                    match lane {
                        LaneId::Track(track) => {
                            ui.set_width(PICTURE_PX.0);
                            let Some(facts) = tracks.get(*track) else { return };
                            match self
                                .readers
                                .entry(*track)
                                .or_default()
                                .get(ui.ctx(), (*track, Again::Changes), &shown.from, PICTURE_PX)
                            {
                                Reading::Ready(info) => {
                                    let note = shown.notes.and_then(|n| n(facts));
                                    let of = Of {
                                        track: *track,
                                        shape: tracks.stored(*track).map_or(facts.kind, |f| f.kind),
                                        origin: &facts.origin,
                                        hue: (shown.colour)(*track),
                                        waits: (shown.waits)(*track),
                                        kept: &self.kept,
                                        place: Place::Window,
                                    };
                                    if let Some(section) = info_card::show(ui, theme, &of, info, note.as_ref()) {
                                        asked.inspect = Some((*track, section));
                                    }
                                }
                                Reading::Failed(e) => _ = ui.label(RichText::new(format!("Not read: {e}")).color(theme.colors.error)),
                                Reading::Waiting => _ = ui.label(RichText::new("Reading…").color(theme.colors.ink3)),
                            }
                        }
                        LaneId::View(id) => {
                            if let Some(m) = measured(id) {
                                view_body(ui, theme, (m, tracks));
                            }
                            (shown.tip)(id, ui);
                        }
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
        asked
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
