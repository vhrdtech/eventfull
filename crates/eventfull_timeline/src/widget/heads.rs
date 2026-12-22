//! The lane heads' own input: a host's note on a track's lane, shown while the pointer rests on its name (TL-134), the
//! lane's menu on a secondary click there (TL-142) or a click on its gear (TL-187) with the host's entries for its
//! track (TL-176), and a drag on a lane's lower edge, which sets its size in the layout (TL-135). A drag past either end of the lanes' area scrolls the lanes, faster the further past it goes.

use std::collections::BTreeMap;

use egui::{CursorIcon, Popup, Pos2, Rect, Response, Sense, SetOpenCommand, Ui, WidgetInfo, WidgetType};
use eventfull_store::LaneTrack;
use eventfull_store::{TrackFacts, Tracks};
use eventfull_view::arrange::{Arrangement, Hit, RaisedOf};
use eventfull_view::status::StoreFacts;
use eventfull_view::{LayoutOwned, Orientation};

use super::comments::Commenting;
use super::expected::{Expected, ExpectedLane, NO_DATA};
use super::head_facts::HeadFacts;
use super::lane_id::LaneId;
use super::lane_menu::{self, LaneActionControl, LaneActionGroup, LanePicture};
use super::list::TrackWords;
use super::status::Lights;
use super::unhide;
use super::views::Views;
use crate::cut::{self, Cut};
use crate::head::HeadIcon;
use crate::theme::Theme;
use crate::window;

/// Between the host's widgets and the gear, in points (TL-215).
const EXTRAS_GAP_PX: f32 = 4.0;
/// Above and below the i button, the row of the host's widgets reaches this far, in points.
const EXTRAS_ROW_PAD_PX: f32 = 2.0;

/// Where a lane's head put the host's widgets and its name (TL-215).
#[derive(Debug, Clone)]
pub(super) struct HeadRow {
    pub(super) track: LaneTrack,
    /// The icon in the kind's place.
    pub(super) icon: HeadIcon,
    /// The name as drawn, cut to fit.
    pub(super) name: Rect,
    /// The host's widgets; none where it added none.
    pub(super) extras: Option<Rect>,
    /// Whether its facts show on a line of their own.
    pub(super) facts: bool,
    /// The parts with a tooltip of their own: the light (TL-243), the badge, the scale's cut texts.
    pub(super) own: Vec<Rect>,
    /// The scale's texts drawn cut.
    pub(super) cuts: Vec<Cut>,
}

/// Lays `host`'s widgets for `track` out in `ui`: a right-to-left row on the line of the i button `button`, from just
/// before `end` (the gear's left, else the button's) back to `start`, where the name starts, cut to `painter`'s clip.
/// Where they went; none where the host added none (TL-215).
pub(super) fn extras(
    ui: &mut Ui,
    painter: &egui::Painter,
    host: &mut dyn HeadExtras,
    track: LaneTrack,
    row: (f32, f32, Rect),
) -> Option<Rect> {
    let (start, end, button) = row;
    let right = (end - EXTRAS_GAP_PX).max(start);
    let ys = (button.top() - EXTRAS_ROW_PAD_PX)..=(button.bottom() + EXTRAS_ROW_PAD_PX);
    let row = Rect::from_x_y_ranges(start..=right, ys);
    let builder = egui::UiBuilder::new()
        .max_rect(row)
        .layout(egui::Layout::right_to_left(egui::Align::Center))
        .id_salt(("eventfull-head-extras", track));
    let mut child = ui.new_child(builder);
    // widgets wider than the room left are cut at the name's start, never drawn over the head's edge
    child.set_clip_rect(painter.clip_rect().intersect(row));
    host.head_extra(track, &mut child);
    let used = child.min_rect().intersect(row);
    (used.width() > 0.0).then_some(used)
}

/// A host's own widgets on the heads of track lanes (TL-215), passed each frame to
/// [Timeline::show_with](super::Timeline::show_with): a pass's light, a mark, a toggle.
pub trait HeadExtras {
    /// Adds the widgets of `track`'s head to `ui`: a right-to-left row along the head's first line, ending just before
    /// its gear (else its i button), cut to the head. Each widget added goes left of the one before; the lane's name
    /// and source badge take the room left of the last, so nothing overlaps at any width. Adding none leaves the head
    /// as it is.
    fn head_extra(&mut self, track: LaneTrack, ui: &mut Ui);
}

impl<F: FnMut(LaneTrack, &mut Ui)> HeadExtras for F {
    fn head_extra(&mut self, track: LaneTrack, ui: &mut Ui) {
        self(track, ui);
    }
}

/// What a host says of a track's lane (TL-134); none: no note. Called while the pointer rests on the lane's name and
/// while its info window is open.
pub type LaneNotes = Box<dyn Fn(&TrackFacts) -> Option<LaneNote>>;

/// What a host says of a track: what it carries, and what wrote the run its lane shows (TL-143); what it is in the
/// host's words, with rows of its own (TL-250).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LaneNote {
    /// What the track carries, a line a paragraph: the first shows on the lane's name, all of them in its info window.
    pub text: String,
    /// What the track is in the host's words (`sound · WAV · 48 kHz · 24-bit`): shows on the lane's name and in its
    /// info window in place of its kind and item type; none: those.
    pub line: Option<String>,
    /// The host's rows of the info window, name and value, under their headings, after the track's own; a heading the
    /// window has already takes the rows at its end.
    pub groups: Vec<(String, Vec<(String, String)>)>,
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
pub type LaneActions = Box<dyn Fn(LaneTrack) -> Vec<LaneAction>>;

/// A host's entry in a lane's menu (TL-176): a command of the host on the lane's track, in a submenu of its own or
/// not, or a choice that holds or not (TL-226).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LaneAction {
    /// The host's name of the command, reported back when it is chosen.
    pub id: String,
    /// What the entry says, a verb first: `Pause audio.vad`.
    pub label: String,
    /// What it does, shown on hover.
    pub hover: String,
    /// Why it does nothing now and what would let it; none: it can be chosen.
    pub off: Option<String>,
    /// The submenus it sits in, outermost first (`["Analyse"]`); empty: the menu itself. Entries of one submenu
    /// show where the first of them stands.
    pub menu: Vec<String>,
    /// For a choice among others, whether it holds now: shown ticked; none: a command.
    pub checked: Option<bool>,
    /// The part of a lane's menu it shows in (TL-317).
    pub group: LaneActionGroup,
    /// How it shows there; [`LaneActionControl::Text`]: a plain line.
    pub control: LaneActionControl,
    /// Its drawing on a tile, a choice or a computed lane's command; none: its label alone.
    pub picture: Option<LanePicture>,
}

/// A host's entry chosen in a lane's menu (TL-176).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaneActionChosen {
    /// The lane's track.
    pub track: LaneTrack,
    /// The entry's [`LaneAction::id`].
    pub id: String,
}

/// The smallest size a drag or the menu gives a lane, in points across the time axis (TL-135).
pub const LANE_ACROSS_MIN_PX: u16 = 16;

/// The largest size a drag or the menu gives a lane: this many times the lanes' area shows across; a bigger lane
/// scrolls (TL-135).
pub const LANE_ACROSS_MAX_TIMES_VIEW: f32 = 3.0;
/// Points either side of a lane's lower edge that grab it.
const EDGE_GRAB_PX: f32 = 3.0;

/// Points past a folded lane's size at which a dragged edge folds the lane (TL-313).
const FOLD_SNAP_PX: f32 = 8.0;
/// ... at which a folded one opens again: further out than it folds, so no spot lies between the two.
const OPEN_SNAP_PX: f32 = 16.0;

/// The largest size a drag or the menu gives a lane, `view_px` the lanes' area across: [LANE_ACROSS_MAX_TIMES_VIEW]
/// times it, at least [LANE_ACROSS_MIN_PX] (TL-135).
pub(super) fn lane_across_max_px(view_px: f32) -> u16 {
    (view_px * LANE_ACROSS_MAX_TIMES_VIEW)
        .round()
        .clamp(f32::from(LANE_ACROSS_MIN_PX), f32::from(u16::MAX)) as u16
}

/// A lane's size, set by a drag on its lower edge or reset by a double-click there (TL-135).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LaneResize {
    /// The lane's track.
    pub track: LaneTrack,
    /// Which way time ran: the size is the lane's for that way only (TL-147).
    pub orientation: Orientation,
    /// Its size across the time axis in points; none: the widget's default for its kind.
    pub across_px: Option<u16>,
    /// The drag ended, or the size was reset, this frame: the size to keep.
    pub done: bool,
}

/// A view lane's size, set by a drag on its lower edge or reset by a double-click there (TL-202).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewResize {
    /// The view's id.
    pub view: String,
    /// Which way time ran: the size is the lane's for that way only.
    pub orientation: Orientation,
    /// Its size across the time axis in points; none: the view's own.
    pub across_px: Option<u16>,
    /// The drag ended, or the size was reset, this frame: the size to keep.
    pub done: bool,
}

/// A size an edge set: a track lane's or a view lane's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Resized {
    Lane(LaneResize),
    View(ViewResize),
}

impl Resized {
    /// `r` as the response's two fields: a track lane's resize, a view lane's.
    pub(super) fn split(r: Option<Self>) -> (Option<LaneResize>, Option<ViewResize>) {
        match r {
            Some(Self::Lane(r)) => (Some(r), None),
            Some(Self::View(r)) => (None, Some(r)),
            None => (None, None),
        }
    }
}

/// What the host gave the heads: its notes on the lanes (TL-134) and its entries in their menus (TL-176).
#[derive(Clone, Copy)]
pub(super) struct Host<'a> {
    pub(super) notes: Option<&'a LaneNotes>,
    pub(super) facts: &'a BTreeMap<LaneTrack, HeadFacts>,
    pub(super) actions: Option<&'a LaneActions>,
    /// The lanes' states: the host's, and the store's.
    pub(super) lights: &'a Lights,
    pub(super) statuses: &'a BTreeMap<LaneTrack, StoreFacts>,
    /// A clip writer takes an edit track's sync lock (TL-192): the menu reports it and leaves the layout.
    pub(super) writes_lock: bool,
}

/// An edit track's sync lock asked for in its lane's menu, where a clip writer takes it (TL-165).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SyncLockAsked {
    /// The lane's track.
    pub(super) track: LaneTrack,
    /// Whether it is to be sync-locked.
    pub(super) on: bool,
}

/// The heads of the track lanes on screen, kept between frames.
#[derive(Default)]
pub(super) struct Heads {
    /// Where each head was last frame.
    pub(super) rects: Vec<(LaneTrack, Rect)>,
    /// The lane whose edge is being dragged.
    drag: Option<EdgeDrag>,
    /// The lane whose edge is held down, moved yet or not.
    edge_held: Option<LaneId>,
    /// Points across the lanes' area shows, as last laid out ([Arrangement::scroll]'s `view`, TL-135).
    pub(super) view_px: f32,
    /// The lanes whose gear is focused or whose menu is open, this frame; then with the i buttons', the last frame's.
    holding: Vec<LaneId>,
    held: Vec<LaneId>,
}

/// A drag on a lane's lower edge.
#[derive(Debug, Clone)]
struct EdgeDrag {
    /// The lane.
    lane: LaneId,
    /// Its size when the drag began.
    from: f32,
    /// Whether it was folded then.
    folded: bool,
    /// The size the layout set then, which a lane dragged until it folds keeps.
    set: Option<u16>,
    /// The pointer when the drag began.
    p0: Pos2,
    /// How far the lanes were scrolled when the drag began: the lanes scrolled since move the edge with them.
    scroll0: f32,
}

/// The view lanes and the comment lane while it is on: what the heads ask of them.
pub(super) type ViewsShown<'a> = (&'a Views, Option<&'a Commenting>);

/// A view lane's own entry chosen in its menu this frame (TL-202): the timeline runs it on the view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ViewActionChosen {
    /// The view's id.
    pub(super) view: String,
    /// The entry's [`LaneAction::id`].
    pub(super) action: String,
}

/// The gears of the lanes, track lanes' and view lanes', and where the host's widgets went on the heads (TL-215).
type Gears<'a> = (&'a [(LaneId, Rect)], &'a [HeadRow]);

impl Heads {
    /// The lanes whose heads show their buttons without the pointer on them: one is focused, or the menu is open.
    pub(super) fn held(&self) -> &[LaneId] {
        &self.held
    }

    /// The lane whose edge is held down, as of the last frame.
    pub(super) fn resizing(&self) -> Option<&LaneId> {
        self.edge_held.as_ref()
    }

    /// Keeps the lanes held for the next frame, those with `focused` i buttons among them.
    pub(super) fn hold(&mut self, ui: &Ui, focused: Option<LaneId>) {
        self.holding.extend(focused);
        if self.held != self.holding {
            core::mem::swap(&mut self.held, &mut self.holding);
            ui.ctx().request_repaint();
        }
    }

    /// Takes the pointer over the heads of `a` drawn at `origin`, track lanes' and view lanes' alike (TL-261): a note
    /// on the hovered name from `notes` under its track's kind from `kinds`, an expected lane named by `expected` while
    /// its track is not in `tracks`, a view's card from `views`; the lane's one menu with the host's entries from
    /// `actions` or the view's own, opened on its head, its gear or as `body` says on its body, told by `moves` whether
    /// a lane's items move and its colour; the menu writes into `layout`. Gives the host's entry
    /// chosen, the sync lock asked for where a clip writer takes it, and a view lane's own entry chosen.
    pub(super) fn frame(
        &mut self,
        ui: &Ui,
        (origin, a, body): (Pos2, &Arrangement, Option<LaneTrack>),
        (theme, tracks, host, moves): (&Theme, &Tracks, Host<'_>, &dyn Fn(LaneTrack) -> lane_menu::Laid),
        gears: Gears<'_>,
        (kinds, expected, views): (&BTreeMap<LaneTrack, TrackWords>, &Expected, ViewsShown<'_>),
        layout: &mut LayoutOwned,
    ) -> (Option<LaneActionChosen>, Option<SyncLockAsked>, Option<ViewActionChosen>) {
        let (gears, rows) = gears;
        let Host { notes, facts: host_facts, actions, lights, statuses, writes_lock } = host;
        let (views, comments) = views;
        let mut chosen = None;
        let mut asked = None;
        let mut view_action = None;
        self.rects.clear();
        self.holding.clear();
        self.view_px = a.scroll.view;
        for (i, slot) in a.visible_slots() {
            let Some(lane) = LaneId::of(slot) else { continue };
            // the full head where one is open beside its strip (TL-314); the strip's cell takes the pointer too
            let raised = a.raised.filter(|r| r.of == RaisedOf::Head(i));
            let cell = window::rect(origin, slot.head).intersect(window::rect(origin, a.head_clip_of(slot)));
            let head = window::rect(origin, raised.map_or(a.head_now(slot), |r| r.place));
            if let Some(track) = lane.track() {
                self.rects.push((track, head));
            }
            let shown = raised.map_or(cell, |r| window::rect(origin, r.shown));
            if !shown.is_positive() {
                continue;
            }
            // the head's card, and what the menu holds besides every lane's settings: a track's, or a view's as measured
            let (resp, of, entries, name, kind) = match &lane {
                LaneId::Track(track) => {
                    let facts = tracks.get(*track);
                    let name = facts.map(|f| f.display.as_str()).or_else(|| expected.get(*track).map(ExpectedLane::name));
                    let said = kinds.get(track);
                    let kind = said.map(|w| w.kind.as_str()).or_else(|| facts.is_none().then_some(NO_DATA));
                    let row = rows.iter().find(|r| r.track == *track);
                    let unsaid = host_facts.get(track).filter(|_| row.is_some_and(|r| !r.facts));
                    let resp = note(ui, (theme, shown, row), (*track, name.unwrap_or_default(), facts, kind), (notes, unsaid));
                    if let Some(row) = row {
                        cut::show(ui, &row.cuts);
                    }
                    let of = lane_menu::Of::Track { facts, laid: moves(*track), writes_lock };
                    (resp, of, actions.map(|f| f(*track)).unwrap_or_default(), name.unwrap_or_default(), kind)
                }
                LaneId::View(id) => {
                    let Some(m) = views.measured(id) else { continue };
                    let resp = view_card(ui, theme, (shown, id, &m.name), (views, comments));
                    (resp, lane_menu::Of::View(m), m.actions.clone(), m.name.as_str(), Some(VIEW_KIND))
                }
            };
            // a secondary click anywhere on the head opens the menu, as one on a track lane's body does (TL-257); the
            // head takes no clicks, so chips and buttons over it (the badge among them) keep their own hover and click.
            // `resp.hovered()` would miss it there: an interactive widget drawn over a non-interactive one claims its
            // hover (egui's own rule), so the position is checked on the pointer itself instead.
            // A click inside leaves it open, so the digits step more than once; a choice of time closes it.
            let gear = gears.iter().find(|(l, _)| *l == lane).map(|(_, r)| gear_click(ui, &lane, *r));
            let in_head = ui.input(|i| i.pointer.interact_pos()).is_some_and(|p| shown.contains(p) || cell.contains(p));
            let on_head = in_head && ui.input(|i| i.pointer.secondary_clicked());
            let on_body = body.is_some_and(|t| lane == LaneId::Track(t));
            let open = on_head || on_body || gear.as_ref().is_some_and(Response::clicked);
            let picked = Popup::menu(&resp)
                .open_memory(open.then_some(SetOpenCommand::Bool(true)))
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .at_pointer_fixed()
                // the panel brings its own
                .frame(egui::Frame::NONE)
                .show(|ui| {
                    // a menu taller than the window scrolls, so its last settings stay in reach
                    let room = ui.ctx().content_rect().height() - 2.0 * MENU_EDGE_PX;
                    egui::ScrollArea::vertical()
                        .max_height(room)
                        .min_scrolled_height(room)
                        .show(ui, |ui| {
                            let hidden = unhide::hidden(tracks, views.names(comments.is_some()), layout);
                            let status = lane.track().map(|t| lights.status(t, statuses.get(&t))).unwrap_or_default();
                            let line = match &of {
                                lane_menu::Of::Track { facts: Some(facts), .. } => notes.and_then(|f| f(facts)?.line),
                                _ => None,
                            };
                            let head = lane_menu::Head {
                                name,
                                line: line.as_deref().or(kind).unwrap_or_default(),
                                status: &status,
                            };
                            lane_menu::show(ui, theme, (&lane, &head, of, &entries), &hidden, a.orientation, layout)
                        })
                        .inner
                });
            if picked.is_some() || gear.is_some_and(|g| g.has_focus()) {
                self.holding.push(lane.clone());
            }
            let picked = picked.map(|r| r.inner).unwrap_or_default();
            match (&lane, picked.host) {
                (LaneId::Track(track), Some(id)) => chosen = Some(LaneActionChosen { track: *track, id }),
                (LaneId::View(view), Some(action)) => view_action = Some(ViewActionChosen { view: view.clone(), action }),
                (_, None) => {}
            }
            if let (Some(track), Some(on)) = (lane.track(), picked.sync_lock) {
                asked = Some(SyncLockAsked { track, on });
            }
        }
        (chosen, asked, view_action)
    }

    /// Takes the pointer on the edges of the lanes of `a` drawn at `origin` (TL-135): a drag or a double-click on one
    /// writes the lane's size into `layout`, and a drag past either end of the lanes' area moves `scroll`. Gives the
    /// size an edge set.
    pub(super) fn edges(
        &mut self,
        ui: &Ui,
        (origin, a, scroll): (Pos2, &Arrangement, &mut f32),
        layout: &mut LayoutOwned,
    ) -> Option<Resized> {
        let area = window::rect(origin, a.heads);
        let pinned_area = window::rect(origin, a.pinned_head);
        // the edges after every head, so the next lane's head does not cover the half of an edge inside it; the
        // dragged lane's edge also where the drag took it out of the lanes' area
        let mut resized = None;
        self.edge_held = None;
        for (i, slot) in a.slots.iter().enumerate() {
            // a lane that slides in or out has no edge to hold
            let Some(lane) = LaneId::of(slot).filter(|_| slot.shown.is_none()) else {
                continue;
            };
            let dragged = self.drag.as_ref().is_some_and(|d| d.lane == lane);
            let edge = edge_band(a.orientation, window::rect(origin, slot.head));
            let part = if slot.pinned { pinned_area } else { area };
            // along the full head open beside a strip as well, where that is as high as the lane (TL-314)
            let raised = a
                .raised
                .filter(|r| r.of == RaisedOf::Head(i) && a.orientation == Orientation::Horizontal)
                .map(|r| window::rect(origin, r.shown).right());
            let reach = |r: Rect| r.with_max_x(raised.unwrap_or(r.right()));
            let band = if dragged { reach(edge) } else { reach(edge).intersect(reach(part)) };
            if !band.is_positive() || !(a.visible(slot) || dragged) {
                continue;
            }
            let size = slot.across1 - slot.across0;
            // a pinned lane does not scroll: its edge moves with the pointer alone
            let scrolled = if slot.pinned { 0.0 } else { a.scroll.offset };
            if let Some(r) = self.edge(ui, (a.orientation, band), (lane, size, scrolled, a.scroll.view), layout) {
                resized = Some(r);
            }
        }
        if let Some(d) = &self.drag {
            *scroll = auto_scroll(ui, a.orientation, area, d.p0).map_or(*scroll, |by| a.clamp_scroll(*scroll + by));
        }
        resized
    }

    /// The pointer on the lower edge of `lane`, `size` across: the resize pointer over it, a drag sets the size, a
    /// double-click resets it. Dragged down to a folded lane's size the lane folds and keeps the size it had, dragged on
    /// from there it opens (TL-313); a double-click opens a folded one.
    fn edge(
        &mut self,
        ui: &Ui,
        (o, band): (Orientation, Rect),
        (lane, size, scrolled, view_px): (LaneId, f32, f32, f32),
        layout: &mut LayoutOwned,
    ) -> Option<Resized> {
        let resp = ui.interact(band, ui.id().with(lane.key("eventfull-lane-edge")), Sense::click_and_drag());
        if resp.hovered() || resp.dragged() {
            ui.ctx().set_cursor_icon(match o {
                Orientation::Horizontal => CursorIcon::ResizeVertical,
                Orientation::Vertical => CursorIcon::ResizeHorizontal,
            });
        }
        if resp.is_pointer_button_down_on() {
            self.edge_held = Some(lane.clone());
        }
        if resp.double_clicked() {
            self.drag = None;
            if lane.folded(layout) {
                lane.set_folded(layout, false);
                ui.ctx().request_repaint();
                return None;
            }
            return Some(lane.set_size_px(layout, o, None, true));
        }
        if resp.drag_started()
            && let Some(p0) = ui.input(|i| i.pointer.press_origin())
        {
            self.drag = Some(EdgeDrag {
                lane: lane.clone(),
                from: size,
                folded: lane.folded(layout),
                set: lane.size_px(layout, o),
                p0,
                scroll0: scrolled,
            });
        }
        let d = self.drag.clone()?;
        let done = resp.drag_stopped();
        if d.lane != lane || !(resp.dragged() || done) {
            return None;
        }
        let p = ui.input(|i| i.pointer.latest_pos()).unwrap_or(d.p0);
        let moved = match o {
            Orientation::Horizontal => p.y - d.p0.y,
            Orientation::Vertical => p.x - d.p0.x,
        };
        let size = d.from + moved + scrolled - d.scroll0;
        if done {
            self.drag = None;
        }
        let folded = lane.folded(layout);
        let snap = if folded { OPEN_SNAP_PX } else { FOLD_SNAP_PX };
        // a lane set as small as this folds only when dragged smaller
        let fold = !layout.lanes_stay_open && size < f32::from(layout.folded_px()) + snap && (d.folded || size < d.from);
        if fold != folded {
            lane.set_folded(layout, fold);
            ui.ctx().request_repaint();
        }
        // folded it keeps the size from before the drag, for when the arrow opens it
        let px = if fold { d.set } else { Some(across_px(size, view_px)) };
        if lane.size_px(layout, o) == px && !done {
            return None;
        }
        Some(lane.set_size_px(layout, o, px, done))
    }
}

/// The card over view lane `id`'s head `shown`, named `name`: its name and kind, and what the view says of itself
/// (TL-214), from `views` or the comment lane `comments`; its name for assistive tools.
fn view_card(ui: &Ui, theme: &Theme, (shown, id, name): (Rect, &str, &str), (views, comments): ViewsShown<'_>) -> Response {
    let resp = ui.interact(shown, ui.id().with(("eventfull-lane-head", id)), Sense::hover());
    resp.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, name));
    if !resp.hovered() {
        return resp;
    }
    resp.on_hover_ui_at_pointer(|ui| {
        crate::card::summary(ui, theme, name, (Some(VIEW_KIND), None, None));
        views.head_tip(comments, id, ui, theme);
    })
}

/// What a view lane's card and menu call its kind.
const VIEW_KIND: &str = "view";

/// The room a lane's menu leaves above and below it in the window, in points.
const MENU_EDGE_PX: f32 = 16.0;

/// The track whose lane body took a secondary click this frame, `hover` the hit under the pointer on `a`: the lane's
/// menu opens there as on its head (TL-257). None over the selection, where `on_selection` says the selection's menu
/// opens instead, and on a view lane, whose body keeps its own clicks.
pub(super) fn body_click(ui: &Ui, (hover, a): (Option<&Hit>, &Arrangement), on_selection: impl FnOnce(Pos2) -> bool) -> Option<LaneTrack> {
    let Some(Hit::Lane { slot, .. }) = hover else { return None };
    if !ui.input(|i| i.pointer.secondary_clicked()) {
        return None;
    }
    let track = a.slots.get(*slot)?.track()?;
    let p = window::hover_pos(ui)?;
    (!on_selection(p)).then_some(track)
}

/// The gear of `lane` in `r`: a click opens the lane's menu, as a secondary click on the head does (TL-187).
fn gear_click(ui: &Ui, lane: &LaneId, r: Rect) -> Response {
    let resp = ui.interact(r, ui.id().with(lane.key("eventfull-lane-gear")), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, "Lane settings"));
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.on_hover_text("Lane settings: the lane's menu, also on a right click on its head")
}

/// The head of `track`, `name`, named for assistive tools; while the pointer rests there, a compact tooltip: its name,
/// its kind and item type `kind`, where its items come from (CORE-200), and the first paragraph of the host's note
/// (TL-143). The host's facts take the kind's place where the head has no line for them, `unsaid` (TL-319). None over the
/// host's widgets (TL-215) and the parts of `row` with tooltips of their own.
fn note(
    ui: &Ui,
    (theme, shown, row): (&Theme, Rect, Option<&HeadRow>),
    (track, name, facts, kind): (LaneTrack, &str, Option<&TrackFacts>, Option<&str>),
    (notes, unsaid): (Option<&LaneNotes>, Option<&HeadFacts>),
) -> Response {
    let resp = ui.interact(shown, ui.id().with(("eventfull-lane-head", track)), Sense::hover());
    resp.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, name));
    let on_own = resp
        .hover_pos()
        .is_some_and(|p| row.is_some_and(|r| r.extras.iter().chain(&r.own).any(|r| r.contains(p))));
    if !resp.hovered() || on_own {
        return resp;
    }
    let note = facts.zip(notes).and_then(|(f, notes)| notes(f));
    let host_line = unsaid.map(|f| f.text.as_str());
    let kind = host_line.or(note.as_ref().and_then(|n| n.line.as_deref())).or(kind);
    let origin = facts.and_then(eventfull_view::sheet::origin_line);
    // at the pointer: a tall head's own rect would put the note far under it
    resp.on_hover_ui_at_pointer(|ui| {
        crate::card::summary(ui, theme, name, (kind, origin.as_deref(), note.as_ref().map(LaneNote::summary)));
    })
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

/// A dragged size as whole points, within [LANE_ACROSS_MIN_PX] and [lane_across_max_px] of `view_px`.
fn across_px(size: f32, view_px: f32) -> u16 {
    size.round().clamp(f32::from(LANE_ACROSS_MIN_PX), f32::from(lane_across_max_px(view_px))) as u16
}
