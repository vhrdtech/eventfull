//! The lanes a person selects and moves by their heads (TL-18).
//!
//! A click on a head selects its lane alone, with the command key it joins or leaves the others, with shift every lane
//! from the last one clicked is selected; Escape lets go of them. A head dragged takes its lane along, or every
//! selected lane when it is one of them: the layout holds the order the lanes would drop into while the drag runs, the
//! others ease aside, and a card of the head follows the pointer until it settles in its lane. Escape puts them back.
//!
//! The heads are placed under everything else on them: chips, buttons and a lane's edge keep their own clicks and drags.
//! What a drag lands on is [eventfull_view::reorder]'s.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use egui::{Align2, CursorIcon, LayerId, Order, Painter, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, WidgetInfo, WidgetType};
use egui::{pos2, vec2};
use eventfull_store::LaneTrack;
use eventfull_view::arrange::{Area, Arrangement, Slot, SlotKind};
use eventfull_view::lanes::{Entry, Lanes, TrackInfo};
use eventfull_view::reorder::{Block, Spot, move_lanes};
use eventfull_view::{GroupKeyOwned, LayoutOwned, Orientation, Selection, ViewState};

use super::Timeline;
use super::lane_id::LaneId;
use crate::head::grid::RAIL_PX;
use crate::theme::Theme;
use crate::window;

/// A lane head's id within the window's, by its lane ([LaneId::key]).
pub(super) const HEAD_KEY: &str = "eventfull-lane-organize";
/// Why a view lane's head cannot be dragged.
const VIEW_STAYS: &str = "This lane keeps the place its view asks for";
/// The room left of a name on the dragged card.
const CARD_PAD_PX: f32 = 8.0;

/// The lanes selected by their heads, the drag that moves them and what still eases.
#[derive(Debug, Default)]
pub(super) struct Organize {
    picked: BTreeSet<LaneId>,
    /// The lane last clicked, where a shift-click's range starts.
    from: Option<LaneId>,
    drag: Option<Drag>,
    /// The card of the lane dropped last, on its way there.
    settling: Option<Settling>,
    /// Where each row was drawn in the last frame; kept only while a drag or an easing runs.
    drawn: BTreeMap<Row, f32>,
    /// Rows drawn away from their place, on their way to it.
    sliding: BTreeMap<Row, Slide>,
    /// The layout's order changed since the rows were last laid out.
    moved: bool,
}

/// A row of the lanes, whatever its place.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Row {
    Lane(LaneId),
    Group(GroupKeyOwned),
}

impl Row {
    fn of(slot: &Slot) -> Option<Self> {
        match &slot.kind {
            SlotKind::Group { key, .. } => Some(Self::Group(key.clone())),
            _ => LaneId::of(slot).map(Self::Lane),
        }
    }

    fn entry(e: &Entry) -> Self {
        match e {
            Entry::Group { key, .. } => Self::Group(key.clone()),
            Entry::View { view, .. } => Self::Lane(LaneId::View(view.clone())),
            Entry::Track { track, .. } => Self::Lane(LaneId::Track(*track)),
        }
    }
}

/// How far a row is from its place, and for how long it has been easing there.
#[derive(Debug, Clone, Copy)]
struct Slide {
    from: f32,
    gone: Duration,
}

/// Lanes held by a head.
#[derive(Debug, Clone)]
struct Drag {
    grabbed: LaneTrack,
    block: Block,
    /// The layout and the lanes as they were: every spot is found among these, and Escape goes back to them.
    layout: LayoutOwned,
    lanes: Lanes,
    /// The lane group the block is in: its index in [Lanes::groups].
    group: usize,
    /// Points across of each row as the drag started.
    sizes: BTreeMap<Row, f32>,
    /// Points across of the block's rows before the grabbed head, and of all of them.
    lead: f32,
    height: f32,
    /// The pointer's place in the grabbed head, across.
    hold: f32,
    /// Where the block would drop now; none before it first moved.
    spot: Option<(bool, Spot)>,
}

/// A dropped card on its way to its lane's head.
#[derive(Debug, Clone)]
struct Settling {
    lane: LaneTrack,
    /// How many lanes it stood for.
    count: usize,
    from: Rect,
    gone: Duration,
}

/// What is left of an easing `gone` into `length`, 1 to 0: fast first, slow at the end.
fn left(gone: Duration, length: Duration) -> f32 {
    if length.is_zero() {
        return 0.0;
    }
    (1.0 - gone.as_secs_f32() / length.as_secs_f32()).clamp(0.0, 1.0).powi(3)
}

/// The start of `r` across the time axis.
fn across(o: Orientation, r: Area) -> f32 {
    match o {
        Orientation::Horizontal => r.y0,
        Orientation::Vertical => r.x0,
    }
}

/// `p` across the time axis.
fn pointer_across(o: Orientation, p: Pos2) -> f32 {
    match o {
        Orientation::Horizontal => p.y,
        Orientation::Vertical => p.x,
    }
}

/// Moves `r` by `by` points across the time axis.
fn shift(o: Orientation, r: &mut Area, by: f32) {
    match o {
        Orientation::Horizontal => {
            r.y0 += by;
            r.y1 += by;
        }
        Orientation::Vertical => {
            r.x0 += by;
            r.x1 += by;
        }
    }
}

impl Organize {
    /// Whether a head is held or anything still eases.
    pub(super) fn moving(&self) -> bool {
        self.drag.is_some() || self.settling.is_some() || self.moved || !self.sliding.is_empty()
    }

    /// Whether a head is held: the lanes' scroll keeps to no lane then.
    pub(super) fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// Escape: a drag goes back where it started, else the selected lanes are let go, once `view` has nothing selected.
    pub(super) fn escape(&mut self, ui: &Ui, view: &ViewState, layout: &mut LayoutOwned) {
        let clears = !self.picked.is_empty() && *view.selection() == Selection::default();
        if ui.ctx().egui_wants_keyboard_input() || !(self.drag.is_some() || clears) || !crate::input::pressed(ui, "select.clear") {
            return;
        }
        if let Some(d) = self.drag.take() {
            *layout = d.layout;
            self.moved = true;
        } else {
            self.picked.clear();
        }
    }

    /// Moves the rows of `a` that changed place `dt` further from where they were drawn, over `length`; asks for the
    /// next frame while any is on its way.
    pub(super) fn ease(&mut self, ctx: &egui::Context, a: &mut Arrangement, (dt, length): (Duration, Duration)) {
        if !self.moving() {
            self.drawn.clear();
            return;
        }
        let o = a.orientation;
        let moved = core::mem::take(&mut self.moved);
        for s in self.sliding.values_mut() {
            s.gone = s.gone.saturating_add(dt);
        }
        self.sliding.retain(|_, s| s.gone < length);
        let mut drawn = BTreeMap::new();
        let mut place = |row: Row, at: f32| {
            if moved {
                let from = self.drawn.get(&row).map_or(0.0, |was| was - at);
                if from.abs() >= 0.5 && !length.is_zero() {
                    self.sliding.insert(row.clone(), Slide { from, gone: Duration::ZERO });
                } else {
                    self.sliding.remove(&row);
                }
            }
            let by = self.sliding.get(&row).map_or(0.0, |s| s.from * left(s.gone, length));
            drawn.insert(row, at + by);
            by
        };
        for s in &mut a.slots {
            let Some(row) = Row::of(s) else { continue };
            let by = place(row, across(o, s.body));
            shift(o, &mut s.head, by);
            shift(o, &mut s.body, by);
            s.shown = s.shown.map(|(from, to)| (from + by, to + by));
        }
        for g in &mut a.groups {
            // with time across a group's head is its own row, which eased above; with time down it stands over its lanes
            let by = match o {
                Orientation::Horizontal => {
                    let slide = self.sliding.get(&Row::Group(g.key.clone()));
                    slide.map_or(0.0, |s| s.from * left(s.gone, length))
                }
                Orientation::Vertical => 0.0,
            };
            shift(o, &mut g.area, by);
        }
        self.drawn = drawn;
        if let Some(s) = &mut self.settling {
            s.gone = s.gone.saturating_add(dt);
        }
        if self.settling.as_ref().is_some_and(|s| s.gone >= length) {
            self.settling = None;
        }
        if self.moving() {
            ctx.request_repaint();
        }
    }

    /// Takes the clicks and drags of the heads in `a`, before anything on them is placed; a drag's lanes come from
    /// `lanes`.
    pub(super) fn heads(
        &mut self,
        ui: &Ui,
        (origin, a): (Pos2, &Arrangement),
        name: &dyn Fn(&LaneId) -> String,
        (lanes, layout): (&Lanes, &LayoutOwned),
        part: core::ops::Range<usize>,
    ) {
        for (i, slot) in a.slots.iter().enumerate().take(part.end).skip(part.start) {
            let Some(lane) = LaneId::of(slot) else { continue };
            let held = self.drag.as_ref().is_some_and(|d| lane.track() == Some(d.grabbed));
            if !(held || a.visible(slot)) {
                continue;
            }
            let shown = window::rect(origin, slot.head).intersect(window::rect(origin, a.head_clip_of(slot)));
            if !shown.is_positive() {
                continue;
            }
            let resp = ui.interact(shown, ui.id().with(lane.key(HEAD_KEY)), Sense::click_and_drag());
            let picked = self.picked.contains(&lane);
            resp.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, true, picked, format!("Lane {}", name(&lane))));
            self.act(ui, (origin, a), &resp, (i, lane), (lanes, layout));
        }
    }

    /// The pointer on the full head open beside a strip (TL-314), `resp`, as on the strip's own.
    pub(super) fn raised(
        &mut self,
        ui: &Ui,
        (origin, a): (Pos2, &Arrangement),
        resp: &egui::Response,
        (lanes, layout): (&Lanes, &LayoutOwned),
    ) {
        if let Some((i, slot)) = a.raised_slot()
            && let Some(lane) = LaneId::of(slot)
        {
            self.act(ui, (origin, a), resp, (i, lane), (lanes, layout));
        }
    }

    /// Selects or takes hold of `lane`, slot `i` of `a`, by what `resp` did on its head.
    fn act(
        &mut self,
        ui: &Ui,
        (origin, a): (Pos2, &Arrangement),
        resp: &egui::Response,
        (i, lane): (usize, LaneId),
        (lanes, layout): (&Lanes, &LayoutOwned),
    ) {
        if resp.clicked() {
            self.click(ui, a, (i, lane));
        } else if resp.drag_started_by(egui::PointerButton::Primary) {
            self.start(ui, (origin, a), &lane, (lanes, layout));
        } else if resp.dragged_by(egui::PointerButton::Primary) && lane.track().is_none() {
            stays(ui, resp);
        }
    }

    /// Selects `lane` alone.
    pub(super) fn pick(&mut self, lane: LaneId) {
        self.picked = BTreeSet::from([lane.clone()]);
        self.from = Some(lane);
    }

    /// A click on the head of `lane`, slot `at` of `a`.
    fn click(&mut self, ui: &Ui, a: &Arrangement, (at, lane): (usize, LaneId)) {
        let keys = ui.input(|i| i.modifiers);
        if keys.shift {
            let from = self.from.as_ref().and_then(|f| a.slots.iter().position(|s| LaneId::of(s).as_ref() == Some(f)));
            let from = from.unwrap_or(at);
            if !keys.command {
                self.picked.clear();
            }
            let range = a.slots.iter().take(from.max(at) + 1).skip(from.min(at));
            self.picked.extend(range.filter_map(LaneId::of));
            return;
        }
        let alone = self.picked.len() == 1 && self.picked.contains(&lane);
        if keys.command {
            if !self.picked.remove(&lane) {
                self.picked.insert(lane.clone());
            }
        } else {
            self.picked.clear();
            if !alone {
                self.picked.insert(lane.clone());
            }
        }
        self.from = Some(lane);
    }

    /// A drag starts on the head of `lane`: of every selected lane with it, or of it alone, selected then.
    fn start(&mut self, ui: &Ui, (origin, a): (Pos2, &Arrangement), lane: &LaneId, (lanes, layout): (&Lanes, &LayoutOwned)) {
        let Some(grabbed) = lane.track() else { return };
        if !self.picked.contains(lane) {
            self.pick(lane.clone());
        }
        let tracks: BTreeSet<LaneTrack> = self.picked.iter().filter_map(LaneId::track).collect();
        let Some((group, block)) = lanes
            .groups
            .iter()
            .enumerate()
            .find_map(|(i, g)| Some((i, Block::new(&g.pinned, &g.entries, &tracks, grabbed)?)))
        else {
            return;
        };
        let (Some(g), Some(slot)) = (lanes.groups.get(group), a.slots.iter().find(|s| s.track() == Some(grabbed))) else {
            return;
        };
        let sizes: BTreeMap<Row, f32> = a.slots.iter().filter_map(|s| Some((Row::of(s)?, s.across1 - s.across0))).collect();
        let marks = block.marks(&g.pinned).into_iter().chain(block.marks(&g.entries));
        let (mut lead, mut height, mut reached) = (0.0, 0.0, false);
        for (e, _) in g.pinned.iter().chain(&g.entries).zip(marks).filter(|(_, m)| *m) {
            let size = sizes.get(&Row::entry(e)).copied().unwrap_or(0.0);
            reached |= matches!(e, Entry::Track { track, .. } if *track == grabbed);
            if !reached {
                lead += size;
            }
            height += size;
        }
        let press = ui.input(|i| i.pointer.press_origin()).unwrap_or(origin);
        let hold = pointer_across(a.orientation, press - origin.to_vec2()) - across(a.orientation, slot.body);
        self.settling = None;
        self.drag = Some(Drag {
            grabbed,
            block,
            layout: layout.clone(),
            lanes: lanes.clone(),
            group,
            sizes,
            lead,
            height,
            hold,
            spot: None,
        });
    }

    /// Follows the drag: scrolls the lanes past their ends, writes where the block would drop into `layout`, and lets
    /// go of it with the button. `lanes` is what this frame drew, `infos` the tracks they are built from.
    pub(super) fn follow(
        &mut self,
        ui: &Ui,
        (origin, a, scroll): (Pos2, &Arrangement, &mut f32),
        (lanes, infos): (&Lanes, &dyn Fn() -> Vec<TrackInfo>),
        layout: &mut LayoutOwned,
    ) {
        let Some(d) = &mut self.drag else { return };
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        let Some(p) = ui.input(|i| i.pointer.latest_pos()) else { return };
        let o = a.orientation;
        if !ui.input(|i| i.pointer.primary_down()) {
            let card = card(origin, a, d, p);
            self.settling = card.map(|from| Settling {
                lane: d.grabbed,
                count: d.block.roots().len(),
                from,
                gone: Duration::ZERO,
            });
            if *lanes == d.lanes {
                // back where it started: the layout says no more than before
                *layout = d.layout.clone();
            }
            self.drag = None;
            ui.ctx().request_repaint();
            return;
        }
        let area = window::rect(origin, a.heads);
        let at = pointer_across(o, p);
        let range = match o {
            Orientation::Horizontal => area.y_range(),
            Orientation::Vertical => area.x_range(),
        };
        let local = pointer_across(o, p - origin.to_vec2());
        let pinned = !a.pinned.is_empty() && local < across(o, a.body);
        if !pinned && let Some(by) = window::past_edge_px(ui, at, range) {
            *scroll = a.clamp_scroll(*scroll + by);
        }
        let (Some(was), Some(now)) = (d.lanes.groups.get(d.group), lanes.groups.get(d.group)) else {
            return;
        };
        let (was, now) = if pinned {
            (&was.pinned, &now.pinned)
        } else {
            (&was.entries, &now.entries)
        };
        // where the list starts, from its first row with a slot of its own
        let start = now.iter().map(Row::entry).find_map(|row| {
            let s = a.slots.iter().find(|s| s.pinned == pinned && Row::of(s).as_ref() == Some(&row))?;
            Some(s.across0)
        });
        let edge = if pinned {
            across(o, a.pinned)
        } else {
            across(o, a.body) - a.scroll.offset
        };
        let at = local - d.hold - d.lead - edge - start.unwrap_or(0.0);
        let size = |e: &Entry| d.sizes.get(&Row::entry(e)).copied().unwrap_or(0.0);
        let spot = (pinned, d.block.spot((was, pinned), size, (at, d.height)));
        if d.spot.as_ref() == Some(&spot) {
            return;
        }
        *layout = d.layout.clone();
        move_lanes(layout, &infos(), d.block.roots(), &spot.1);
        d.spot = Some(spot);
        self.moved = true;
        ui.ctx().request_repaint();
    }

    /// Marks the selected lanes of `a` over what was drawn: a wash and a bar on the head, a line along each edge of
    /// the body; the dragged or dropped card above it all.
    pub(super) fn paint(&self, ui: &Ui, theme: &Theme, (origin, a): (Pos2, &Arrangement), name: &dyn Fn(&LaneId) -> String) {
        let c = &theme.colors;
        for (_, slot) in a.visible_slots() {
            if !LaneId::of(slot).is_some_and(|l| self.picked.contains(&l)) {
                continue;
            }
            let clip = ui.painter().with_clip_rect(window::rect(origin, a.head_clip_of(slot)));
            wash(&clip, theme, window::rect(origin, slot.head), a.orientation);
            if let Some(r) = a.raised.filter(|_| a.raised_slot().is_some_and(|(_, s)| s.kind == slot.kind)) {
                let clip = ui.painter().with_clip_rect(window::rect(origin, r.shown));
                wash(&clip, theme, window::rect(origin, r.place), a.orientation);
            }
            let body = window::rect(origin, slot.body);
            let clip = ui.painter().with_clip_rect(window::rect(origin, a.clip_of(slot)));
            let edges = match a.orientation {
                Orientation::Horizontal => [[body.left_top(), body.right_top()], [body.left_bottom(), body.right_bottom()]],
                Orientation::Vertical => [[body.left_top(), body.left_bottom()], [body.right_top(), body.right_bottom()]],
            };
            for e in edges {
                clip.line_segment(e, Stroke::new(theme.sizes.hairline_px, c.accent));
            }
        }
        let layer = LayerId::new(Order::Foreground, ui.id().with("eventfull-lane-card"));
        let above = ui.ctx().layer_painter(layer);
        if let Some(d) = &self.drag
            && let Some(p) = ui.input(|i| i.pointer.latest_pos())
            && let Some(r) = card(origin, a, d, p)
        {
            paint_card(&above, theme, r, (&name(&LaneId::Track(d.grabbed)), d.block.roots().len()));
        }
        if let Some(s) = &self.settling
            && let Some(slot) = a.slots.iter().find(|x| x.track() == Some(s.lane))
        {
            let to = window::rect(origin, slot.head);
            let r = to.lerp_towards(&s.from, left(s.gone, theme.motion.reorder));
            paint_card(&above, theme, r, (&name(&LaneId::Track(s.lane)), s.count));
        }
    }
}

/// The wash and the bar of a selected lane's `head`.
fn wash(painter: &Painter, theme: &Theme, head: Rect, o: Orientation) {
    let c = &theme.colors;
    painter.rect_filled(head, 0.0, c.wash);
    let thick = theme.sizes.selected_bar_px;
    // beside the rail, which keeps its project's colour or its hatch
    let past = head.with_min_x(head.left() + RAIL_PX);
    let bar = match o {
        Orientation::Horizontal => vec2(thick, past.height()),
        Orientation::Vertical => vec2(past.width(), thick),
    };
    painter.rect_filled(Rect::from_min_size(past.min, bar), 0.0, c.accent);
}

/// The held card: the grabbed head at the pointer, where it was grabbed; none once its lane is gone.
fn card(origin: Pos2, a: &Arrangement, d: &Drag, p: Pos2) -> Option<Rect> {
    let slot = a.slots.iter().find(|s| s.track() == Some(d.grabbed))?;
    let head = window::rect(origin, slot.head);
    let at = pointer_across(a.orientation, p) - d.hold;
    let min = match a.orientation {
        Orientation::Horizontal => pos2(head.left(), at),
        Orientation::Vertical => pos2(at, head.top()),
    };
    Some(Rect::from_min_size(min, head.size()))
}

/// The card of a held lane, or of `count` of them.
fn paint_card(painter: &Painter, theme: &Theme, r: Rect, (name, count): (&str, usize)) {
    let c = &theme.colors;
    painter.rect_filled(r, 0.0, c.surface);
    painter.rect_filled(r, 0.0, c.wash);
    painter.rect_stroke(r, 0.0, Stroke::new(theme.sizes.hairline_px, c.accent), StrokeKind::Inside);
    let text = match count {
        0 | 1 => name.to_owned(),
        n => format!("{name} +{}", n - 1),
    };
    let clip = painter.with_clip_rect(r);
    clip.text(r.left_center() + vec2(CARD_PAD_PX, 0.0), Align2::LEFT_CENTER, text, theme.ui_font(), c.ink);
}

/// Says why the dragged head `resp` stays.
fn stays(ui: &Ui, resp: &Response) {
    ui.ctx().set_cursor_icon(CursorIcon::NotAllowed);
    resp.show_tooltip_text(VIEW_STAYS);
}

impl Timeline {
    /// The lanes selected by their heads (TL-18), in no order of the screen; one hidden since stays among them.
    pub fn selected_lanes(&self) -> impl Iterator<Item = &LaneId> {
        self.organize.picked.iter()
    }

    /// The lanes of tracks among those selected by their heads.
    pub(super) fn picked_tracks(&self) -> Vec<LaneTrack> {
        let track = |lane: &LaneId| match lane {
            LaneId::Track(t) => Some(*t),
            LaneId::View(_) => None,
        };
        self.organize.picked.iter().filter_map(track).collect()
    }

    /// What the head of `lane` is called.
    pub(super) fn lane_name(&self, lane: &LaneId) -> String {
        match lane {
            LaneId::Track(t) => {
                let known = self.shown.tracks.get(*t).map(|f| f.display.as_str());
                known
                    .or_else(|| self.expected.get(*t).map(super::ExpectedLane::name))
                    .unwrap_or_default()
                    .to_owned()
            }
            LaneId::View(id) => self.views.measured(id).map(|m| m.name.clone()).unwrap_or_default(),
        }
    }

    /// The tracks the lanes are built from: the catalogue's, and those the host expects.
    pub(super) fn lane_infos(&self) -> Vec<TrackInfo> {
        let tracks = &self.shown.tracks;
        let mut infos: Vec<TrackInfo> = tracks.facts().map(|f| TrackInfo::of(f, tracks)).collect();
        infos.extend(self.expected.missing(tracks).map(|e| e.info.clone()));
        infos
    }
}
