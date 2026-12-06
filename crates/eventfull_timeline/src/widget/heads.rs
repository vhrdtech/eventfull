//! The lane heads' own input: a host's note on a track's lane, shown while the pointer rests on its name (TL-134), the
//! lane's menu on a secondary click there (TL-142) or a click on its gear (TL-187) with the host's entries for its
//! track (TL-176), and a drag on a lane's lower edge, which sets its size in the layout (TL-135). A drag past either end of the lanes' area scrolls the lanes, faster the further past it goes.

use std::collections::BTreeMap;

use egui::{CursorIcon, Popup, Pos2, Rect, Response, Sense, SetOpenCommand, Ui, WidgetInfo, WidgetType};
use eventfull_core::TrackId;
use eventfull_store::{TrackFacts, Tracks};
use eventfull_view::arrange::Arrangement;
use eventfull_view::{LayoutOwned, Orientation};

use super::expected::{Expected, ExpectedLane, NO_DATA};
use super::lane_menu;
use crate::theme::Theme;
use crate::window;

/// The gear's box, in points: the i button's size.
const GEAR_PX: f32 = super::info::BUTTON_PX;
/// Between the gear and the i button, in points.
const GEAR_GAP_PX: f32 = 2.0;

/// The box of a lane's gear: just left of its i button `button`. None where it would leave the head.
pub(super) fn gear_rect(button: Rect) -> Option<Rect> {
    let left = button.left() - GEAR_GAP_PX - GEAR_PX;
    Some(Rect::from_min_size(Pos2::new(left, button.top()), egui::vec2(GEAR_PX, GEAR_PX))).filter(|g| g.left() > 0.0)
}

/// Paints a lane's gear in `r`, dark while the pointer is over it, else as faint as the i button (TL-187).
pub(super) fn paint_gear(painter: &egui::Painter, theme: &Theme, r: Rect) {
    let hover = painter.ctx().pointer_hover_pos().is_some_and(|p| r.contains(p));
    let ink = if hover { theme.colors.ink } else { theme.colors.ink3 };
    crate::icons::paint_gear(painter, r, theme, ink);
}

/// What a host says of a track's lane (TL-134); none: no note. Called while the pointer rests on the lane's name and
/// while its info window is open.
pub type LaneNotes = Box<dyn Fn(&TrackFacts) -> Option<LaneNote>>;

/// What a host says of a track: what it carries, and what wrote the run its lane shows (TL-143).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LaneNote {
    /// What the track carries, a line a paragraph: the first shows on the lane's name, all of them in its info window.
    pub text: String,
    /// What wrote the run the lane shows, name and value (a pass, each setting it ran with): rows of the info window's
    /// "Written by".
    pub written_by: Vec<(String, String)>,
}

impl LaneNote {
    /// Its first paragraph: what the lane's name shows.
    pub fn summary(&self) -> &str {
        self.text.lines().next().unwrap_or_default()
    }
}

/// A host's entries in the menu of a track's lane (TL-176), above the lane's own settings; empty: none. Called while
/// the menu is open, for an expected lane's track too, before it is in the store.
pub type LaneActions = Box<dyn Fn(TrackId) -> Vec<LaneAction>>;

/// A host's entry in a lane's menu (TL-176): a command of the host on the lane's track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaneAction {
    /// The host's name of the command, reported back when it is chosen.
    pub id: String,
    /// What the entry says, a verb first: `Pause audio.vad`.
    pub label: String,
    /// What it does, shown on hover.
    pub hover: String,
    /// Why it does nothing now and what would let it; none: it can be chosen.
    pub off: Option<String>,
}

/// A host's entry chosen in a lane's menu (TL-176).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaneActionChosen {
    /// The lane's track.
    pub track: TrackId,
    /// The entry's [`LaneAction::id`].
    pub id: String,
}

/// The smallest size a drag gives a lane, in points across the time axis (TL-135).
pub const LANE_ACROSS_MIN_PX: u16 = 16;
/// The largest size a drag gives a lane, in points across the time axis.
pub const LANE_ACROSS_MAX_PX: u16 = 800;
/// Points either side of a lane's lower edge that grab it.
const EDGE_GRAB_PX: f32 = 3.0;

/// A lane's size, set by a drag on its lower edge or reset by a double-click there (TL-135).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LaneResize {
    /// The lane's track.
    pub track: TrackId,
    /// Which way time ran: the size is the lane's for that way only (TL-147).
    pub orientation: Orientation,
    /// Its size across the time axis in points; none: the widget's default for its kind.
    pub across_px: Option<u16>,
    /// The drag ended, or the size was reset, this frame: the size to keep.
    pub done: bool,
}

/// What the host gave the heads: its notes on the lanes (TL-134) and its entries in their menus (TL-176).
#[derive(Clone, Copy)]
pub(super) struct Host<'a> {
    pub(super) notes: Option<&'a LaneNotes>,
    pub(super) actions: Option<&'a LaneActions>,
}

/// The heads of the track lanes on screen, kept between frames.
#[derive(Default)]
pub(super) struct Heads {
    /// Where each head was last frame.
    pub(super) rects: Vec<(TrackId, Rect)>,
    /// The lane whose edge is being dragged.
    drag: Option<EdgeDrag>,
}

/// A drag on a lane's lower edge.
#[derive(Debug, Clone, Copy)]
struct EdgeDrag {
    /// The lane's track.
    track: TrackId,
    /// Its size when the drag began.
    from: f32,
    /// The pointer when the drag began.
    p0: Pos2,
    /// How far the lanes were scrolled when the drag began: the lanes scrolled since move the edge with them.
    scroll0: f32,
}

impl Heads {
    /// Takes the pointer over the heads of `a` drawn at `origin`: a note on the hovered name from `notes` under its
    /// track's kind from `kinds`, an expected lane named by `expected` while its track is not in `tracks`, the lane's
    /// menu with the host's entries from `actions`, told by `moves` whether a lane's items move and its colour, a drag
    /// or a double-click on a lane's lower edge; the menu and the edge write into `layout`. A drag on an edge past either
    /// end of the lanes' area moves `scroll`. Gives the size an edge set and the host's entry chosen.
    pub(super) fn frame(
        &mut self,
        ui: &Ui,
        (origin, a, scroll): (Pos2, &Arrangement, &mut f32),
        (theme, tracks, host, moves): (&Theme, &Tracks, Host<'_>, &dyn Fn(TrackId) -> lane_menu::Laid),
        gears: &[(TrackId, Rect)],
        (kinds, expected): (&BTreeMap<TrackId, String>, &Expected),
        layout: &mut LayoutOwned,
    ) -> (Option<LaneResize>, Option<LaneActionChosen>) {
        let Host { notes, actions } = host;
        let mut chosen = None;
        self.rects.clear();
        let area = window::rect(origin, a.heads);
        for (_, slot) in a.visible_slots() {
            let Some(track) = slot.track() else { continue };
            let head = window::rect(origin, slot.head);
            self.rects.push((track, head));
            let shown = head.intersect(area);
            if shown.is_positive() {
                let facts = tracks.get(track);
                let name = facts.map(|f| f.display.as_str()).or_else(|| expected.get(track).map(ExpectedLane::name));
                let kind = kinds.get(&track).map(String::as_str).or_else(|| facts.is_none().then_some(NO_DATA));
                let resp = note(ui, (theme, shown), (track, name.unwrap_or_default(), facts, kind), notes);
                // a secondary click opens the menu; the head takes no clicks, so chips and buttons over it keep theirs.
                // A click inside leaves it open, so the digits step more than once; a choice of time closes it.
                let gear = gears.iter().find(|(t, _)| *t == track).map(|(_, r)| gear_click(ui, track, *r));
                let open = (resp.hovered() && ui.input(|i| i.pointer.secondary_clicked())) || gear.is_some_and(|g| g.clicked());
                let picked = Popup::menu(&resp)
                    .open_memory(open.then_some(SetOpenCommand::Bool(true)))
                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                    .at_pointer_fixed()
                    .show(|ui| {
                        let host = actions.map(|a| a(track)).unwrap_or_default();
                        lane_menu::show(ui, theme, (track, facts, &host), moves(track), layout)
                    });
                if let Some(id) = picked.and_then(|r| r.inner) {
                    chosen = Some(LaneActionChosen { track, id });
                }
            }
        }
        // the edges after every head, so the next lane's head does not cover the half of an edge inside it; the
        // dragged lane's edge also where the drag took it out of the lanes' area
        let mut resized = None;
        let dragged = self.drag.map(|d| d.track);
        for slot in &a.slots {
            let Some(track) = slot.track() else { continue };
            let edge = edge_band(a.orientation, window::rect(origin, slot.head));
            let band = if dragged == Some(track) { edge } else { edge.intersect(area) };
            if !band.is_positive() || !(a.visible(slot) || dragged == Some(track)) {
                continue;
            }
            let size = slot.across1 - slot.across0;
            if let Some(r) = self.edge(ui, (a.orientation, band), (track, size, a.scroll.offset), layout) {
                resized = Some(r);
            }
        }
        if let Some(d) = self.drag {
            *scroll = auto_scroll(ui, a.orientation, area, d.p0).map_or(*scroll, |by| a.clamp_scroll(*scroll + by));
        }
        (resized, chosen)
    }

    /// The pointer on the lower edge of `track`'s lane, `size` across: the resize pointer over it, a drag sets the
    /// size, a double-click resets it.
    fn edge(
        &mut self,
        ui: &Ui,
        (o, band): (Orientation, Rect),
        (track, size, scrolled): (TrackId, f32, f32),
        layout: &mut LayoutOwned,
    ) -> Option<LaneResize> {
        let resp = ui.interact(band, ui.id().with(("eventfull-lane-edge", track.0)), Sense::click_and_drag());
        if resp.hovered() || resp.dragged() {
            ui.ctx().set_cursor_icon(match o {
                Orientation::Horizontal => CursorIcon::ResizeVertical,
                Orientation::Vertical => CursorIcon::ResizeHorizontal,
            });
        }
        if resp.double_clicked() {
            self.drag = None;
            layout.lane_mut(track).set_size_px(o, None);
            return Some(LaneResize { track, orientation: o, across_px: None, done: true });
        }
        if resp.drag_started()
            && let Some(p0) = ui.input(|i| i.pointer.press_origin())
        {
            self.drag = Some(EdgeDrag { track, from: size, p0, scroll0: scrolled });
        }
        let d = self.drag?;
        let done = resp.drag_stopped();
        if d.track != track || !(resp.dragged() || done) {
            return None;
        }
        let p = ui.input(|i| i.pointer.latest_pos()).unwrap_or(d.p0);
        let moved = match o {
            Orientation::Horizontal => p.y - d.p0.y,
            Orientation::Vertical => p.x - d.p0.x,
        };
        let px = across_px(d.from + moved + scrolled - d.scroll0);
        if done {
            self.drag = None;
        }
        let def = layout.lane_mut(track);
        if def.size_px(o) == Some(px) && !done {
            return None;
        }
        def.set_size_px(o, Some(px));
        Some(LaneResize { track, orientation: o, across_px: Some(px), done })
    }
}

/// The gear of `track`'s lane in `r`: a click opens the lane's menu, as a secondary click on the head does (TL-187).
fn gear_click(ui: &Ui, track: TrackId, r: Rect) -> Response {
    let resp = ui.interact(r, ui.id().with(("eventfull-lane-gear", track.0)), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, "Lane settings"));
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.on_hover_text("Lane settings: the lane's menu, also on a right click on its head")
}

/// The head of `track`, `name`, named for assistive tools; while the pointer rests there, a compact tooltip: its name,
/// its kind and item type `kind`, and the first paragraph of the host's note (TL-143).
fn note(
    ui: &Ui,
    (theme, shown): (&Theme, Rect),
    (track, name, facts, kind): (TrackId, &str, Option<&TrackFacts>, Option<&str>),
    notes: Option<&LaneNotes>,
) -> Response {
    let resp = ui.interact(shown, ui.id().with(("eventfull-lane-head", track.0)), Sense::hover());
    resp.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, name));
    if !resp.hovered() {
        return resp;
    }
    let note = facts.zip(notes).and_then(|(f, notes)| notes(f));
    resp.on_hover_ui(|ui| crate::card::summary(ui, theme, name, (kind, note.as_ref().map(LaneNote::summary))))
}

/// The band that grabs the lower edge of the lane whose head is `head`: its bottom with time across, its right side
/// with time down.
fn edge_band(o: Orientation, head: Rect) -> Rect {
    match o {
        Orientation::Horizontal => Rect::from_x_y_ranges(head.x_range(), (head.bottom() - EDGE_GRAB_PX)..=(head.bottom() + EDGE_GRAB_PX)),
        Orientation::Vertical => Rect::from_x_y_ranges((head.right() - EDGE_GRAB_PX)..=(head.right() + EDGE_GRAB_PX), head.y_range()),
    }
}

/// Points to scroll the lanes this frame while an edge is dragged with the pointer past an end of the lanes' `area`
/// across the time axis; none while the pointer is inside it. Asks for the next frame, which scrolls on.
fn auto_scroll(ui: &Ui, o: Orientation, area: Rect, p0: Pos2) -> Option<f32> {
    let p = ui.input(|i| i.pointer.latest_pos()).unwrap_or(p0);
    match o {
        Orientation::Horizontal => window::past_edge_px(ui, p.y, area.y_range()),
        Orientation::Vertical => window::past_edge_px(ui, p.x, area.x_range()),
    }
}

/// A dragged size as whole points, within [LANE_ACROSS_MIN_PX] and [LANE_ACROSS_MAX_PX].
fn across_px(size: f32) -> u16 {
    size.round().clamp(f32::from(LANE_ACROSS_MIN_PX), f32::from(LANE_ACROSS_MAX_PX)) as u16
}
