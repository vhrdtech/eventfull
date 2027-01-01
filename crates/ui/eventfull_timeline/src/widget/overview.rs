//! What a folded group's row shows (TL-313): its lanes in little, a thin strip each in its lane's colour, in the lanes'
//! order. An events track's items are ticks, denser where there are more, states are blocks, a series is its envelope, a
//! grid its heat map; a stretch nothing was recorded in stays empty. Past [STRIPS_MAX] strips the lanes left share the
//! last one. A click on a strip opens the group and selects that lane; its card names it. An open group's row
//! holds its name in a faint ink at its end, and a click anywhere on it folds the group back.

use egui::{Align2, Color32, CursorIcon, Mesh, Painter, Pos2, Rect, Role, Sense, Ui, WidgetInfo};
use eventfull_store::LaneTrack;
use eventfull_view::arrange::{Arrangement, Slot, SlotKind};
use eventfull_view::events::{EventLane, Glyph, Mark, Severity};
use eventfull_view::icons::LaneForm;
use eventfull_view::packets::LaneLook;
use eventfull_view::series::{Channels, VALUE_PAD_PX};
use eventfull_view::{GroupKeyOwned, LayoutOwned, Orientation, TimeAxis};
use ve_theme::Tip;

use super::lane_id::LaneId;
use super::{Content, edit};
use crate::frame::{Frame, PixelGrid};
use crate::lane::layout::{LaneAsk, LaneBody};
use crate::surface::{Body, Layer, Surface};
use crate::theme::Theme;
use crate::window;

/// The strips a folded group's row shows at most.
const STRIPS_MAX: usize = 6;
/// The lanes drawn at most, the ones that share the last strip counted: what a folded group costs a frame is bounded.
const LANES_MAX: usize = 24;
/// Points the strips stay off each edge of the row.
const PAD_PX: f32 = 2.0;
/// Points from an open group's name to the end of its row: past the scroll bar's strip, there or not, so the name stays.
const NAME_PAD_PX: f32 = window::SCROLL_GRAB_PX + 4.0;
/// Points between two strips.
const GAP_PX: f32 = 1.0;
/// The least width of an item, in points: an instant still shows.
const ITEM_MIN_PX: f64 = 1.0;
/// Opacity of an item alone, and of a group of the fewest items; a group's rises to 1 with its count.
const ITEM_ALPHA: f32 = 0.45;
/// Opacity of every other state, so two that touch are told apart; the ones between draw in full.
const STATE_ALPHA: f32 = 0.55;

/// One lane of a folded group: where it draws in the group's row.
#[derive(Debug, Clone)]
struct Strip {
    group: GroupKeyOwned,
    track: LaneTrack,
    /// Its place among the strips of the row.
    place: usize,
    /// The strips of the row.
    of: usize,
}

/// Where a strip takes the pointer, and what it stands for.
pub(super) struct StripCell<'a> {
    pub(super) key: &'a GroupKeyOwned,
    /// The group's name.
    pub(super) label: &'a str,
    /// The lanes of the group.
    pub(super) members: usize,
    /// Its place among the strips of the row.
    pub(super) place: usize,
    /// The lanes drawn in it: one, or those that share the last strip.
    pub(super) tracks: Vec<LaneTrack>,
    /// The lanes past [LANES_MAX] that the last strip leaves out.
    pub(super) more: usize,
    pub(super) rect: Rect,
}

/// What shows of the row of `slot` of `a` drawn at `origin`.
fn clip(origin: Pos2, a: &Arrangement, slot: &Slot) -> Rect {
    window::clear_of_scroll_bar(window::rect(origin, a.clip_of(slot)), origin, a)
}

/// The strips of this frame's folded groups.
#[derive(Default)]
pub(super) struct Overviews {
    strips: Vec<Strip>,
}

impl Overviews {
    /// Takes the lanes of the folded groups on screen in `a` that no lane of `asks` shows already, and asks for them,
    /// `ask` a lane as the layout sets it.
    pub(super) fn ask(&mut self, a: &Arrangement, ask: &dyn Fn(LaneTrack) -> Option<LaneAsk>, asks: &mut Vec<LaneAsk>) {
        self.strips.clear();
        for (_, slot) in a.visible_slots() {
            let SlotKind::Group { key, collapsed: true, members, .. } = &slot.kind else {
                continue;
            };
            let from = asks.len();
            for &track in members {
                if asks.len() - from == LANES_MAX {
                    break;
                }
                if asks.iter().all(|l| l.track != track) {
                    asks.extend(ask(track));
                }
            }
            let Some(lanes) = asks.get_mut(from..) else { continue };
            let of = lanes.len().min(STRIPS_MAX);
            for (i, l) in lanes.iter_mut().enumerate() {
                let strip = Strip { group: key.clone(), track: l.track, place: i.min(of - 1), of };
                #[expect(clippy::cast_possible_truncation, reason = "a few points")]
                let pads = 2.0 * VALUE_PAD_PX as f32;
                // a series keeps its values off its lane's edges: the strip is what lies between
                l.across_px = strip.across(thick(slot, a.orientation)).1 + pads;
                l.look = LaneLook::Glyphs;
                l.form = LaneForm::Auto;
                l.channels = Channels::Overlay;
                l.fold = (1, false);
                self.strips.push(strip);
            }
        }
    }

    /// The strips of the folded group `key`.
    fn of<'a>(&'a self, key: &'a GroupKeyOwned) -> impl Iterator<Item = &'a Strip> {
        self.strips.iter().filter(move |s| s.group == *key)
    }

    /// The cells of the strips on screen, of the folded groups' rows of `a` drawn at `origin`.
    pub(super) fn cells<'a>(&self, origin: Pos2, a: &'a Arrangement) -> Vec<StripCell<'a>> {
        let mut cells = Vec::new();
        for (_, slot) in a.visible_slots() {
            let SlotKind::Group { key, label, collapsed: true, members, .. } = &slot.kind else {
                continue;
            };
            let row = window::rect(origin, slot.body);
            let clip = clip(origin, a, slot);
            let drawn = self.of(key).count();
            for place in 0..self.of(key).next().map_or(0, |s| s.of) {
                let mut strips = self.of(key).filter(|s| s.place == place).peekable();
                let Some(first) = strips.peek() else { continue };
                let rect = first.cell(row, a.orientation).intersect(clip);
                let last = place + 1 == first.of && drawn == LANES_MAX;
                if rect.is_positive() {
                    cells.push(StripCell {
                        key,
                        label,
                        members: members.len(),
                        place,
                        tracks: strips.map(|s| s.track).collect(),
                        more: if last { members.len().saturating_sub(drawn) } else { 0 },
                        rect,
                    });
                }
            }
        }
        cells
    }

    /// The pointer on the groups' rows of `a` drawn at `origin`. A folded group's strip is named by its lanes, `name` a
    /// lane's, and a click opens the group: the lane to select then, and the group. A click on an open group's row folds it in `layout`.
    pub(super) fn frame(
        &self,
        ui: &Ui,
        (origin, a): (Pos2, &Arrangement),
        name: &dyn Fn(&LaneId) -> String,
        layout: &mut LayoutOwned,
    ) -> (Option<LaneId>, Option<GroupKeyOwned>) {
        let (mut chosen, mut opened) = (None, None);
        for (_, slot) in a.visible_slots() {
            let SlotKind::Group { key, label, collapsed, .. } = &slot.kind else {
                continue;
            };
            let row = window::rect(origin, slot.body);
            if *collapsed {
                if slot.tracks().is_empty() {
                    opened = scope_row(ui, (key, label), row.intersect(clip(origin, a, slot))).or(opened);
                }
                continue;
            }
            open_row(ui, (key, label), row.intersect(clip(origin, a, slot)), layout);
        }
        for cell in self.cells(origin, a) {
            let StripCell { key, label, place, tracks, more, rect, .. } = cell;
            let mut names: Vec<String> = tracks.iter().map(|t| name(&LaneId::Track(*t))).collect();
            if more > 0 {
                names.push(format!("{more} more not drawn"));
            }
            let resp = ui.interact(rect, ui.scope_id().with(("eventfull-group-strip", key, place)), Sense::click());
            resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("{label}: {}", names.join(", "))));
            if resp.clicked() {
                opened = Some(key.clone());
                chosen = tracks.first().map(|t| LaneId::Track(*t));
                ui.ctx().request_repaint();
            }
            resp.on_hover_cursor(CursorIcon::PointingHand);
        }
        (chosen, opened)
    }
}

/// The pointer on the folded row `row` of the group `key`, `label`, without a track: a scope of signals (TL-394) or of
/// views. The group where a click opens it.
fn scope_row(ui: &Ui, (key, label): (&GroupKeyOwned, &str), row: Rect) -> Option<GroupKeyOwned> {
    if !row.is_positive() {
        return None;
    }
    let resp = ui.interact(row, ui.scope_id().with(("eventfull-group-scope", key)), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Open group {label}")));
    let is_clicked = resp.clicked();
    resp.on_hover_cursor(CursorIcon::PointingHand);
    is_clicked.then(|| key.clone())
}

/// The pointer on the open row `row` of the group `key`, `label`: a click folds it in `layout`, a drag is the lanes'.
fn open_row(ui: &Ui, (key, label): (&GroupKeyOwned, &str), row: Rect, layout: &mut LayoutOwned) {
    if !row.is_positive() {
        return;
    }
    let resp = ui.interact(row, ui.scope_id().with(("eventfull-group-row", key)), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Fold group {label}")));
    if resp.clicked() {
        layout.set_collapsed(key, true);
        ui.ctx().request_repaint();
    }
    Tip::new("Fold the group")
        .text(format!("{label}: its lanes in one row."))
        .show(resp.on_hover_cursor(CursorIcon::PointingHand));
}

/// The name `label` of an open group in its row `row`: faint, at the end of what the window shows of it: the
/// head says it at the start.
pub(super) fn paint_name(painter: &Painter, theme: &Theme, label: &str, row: Rect) {
    if row.is_positive() {
        let at = row.right_center() - egui::vec2(NAME_PAD_PX, 0.0);
        painter.text(at, Align2::RIGHT_CENTER, label, theme.ui_font(), theme.colors.ink4);
    }
}

impl Strip {
    /// Its start across a row `thick` points across, and its size there.
    fn across(&self, thick: f32) -> (f32, f32) {
        #[expect(clippy::cast_precision_loss, reason = "a few strips")]
        let (place, of) = (self.place as f32, self.of as f32);
        let pitch = (thick - 2.0 * PAD_PX + GAP_PX).max(of) / of;
        (PAD_PX + place * pitch, (pitch - GAP_PX).max(1.0))
    }

    /// Where it draws in `row`.
    fn rect(&self, row: Rect, o: Orientation) -> Rect {
        let (at, size) = self.across(across_of(row, o));
        band(row, o, at, size)
    }

    /// Where it takes the pointer in `row`: no gap between two strips.
    fn cell(&self, row: Rect, o: Orientation) -> Rect {
        #[expect(clippy::cast_precision_loss, reason = "a few strips")]
        let (place, of) = (self.place as f32, self.of as f32);
        let size = across_of(row, o) / of;
        band(row, o, place * size, size)
    }
}

/// The part of `row` from `at` points across, `size` across.
fn band(row: Rect, o: Orientation, at: f32, size: f32) -> Rect {
    match o {
        Orientation::Horizontal => Rect::from_x_y_ranges(row.x_range(), row.top() + at..=row.top() + at + size),
        Orientation::Vertical => Rect::from_x_y_ranges(row.left() + at..=row.left() + at + size, row.y_range()),
    }
}

/// The size of `row` across the time axis.
fn across_of(row: Rect, o: Orientation) -> f32 {
    match o {
        Orientation::Horizontal => row.height(),
        Orientation::Vertical => row.width(),
    }
}

/// The size of `slot` across the time axis.
fn thick(slot: &Slot, o: Orientation) -> f32 {
    match o {
        Orientation::Horizontal => slot.body.height(),
        Orientation::Vertical => slot.body.width(),
    }
}

impl Content<'_, '_> {
    /// The strips of the folded group `key` in its `row`.
    pub(super) fn strips(&mut self, painter: &Painter, key: &GroupKeyOwned, (row, o): (Rect, Orientation), axis: &TimeAxis) {
        let overviews = self.overviews;
        for strip in overviews.of(key) {
            self.strip(painter, strip.track, (strip.rect(row, o), o), axis);
        }
    }

    /// The lane of `track` drawn in the strip `r`.
    fn strip(&mut self, painter: &Painter, track: LaneTrack, (r, o): (Rect, Orientation), axis: &TimeAxis) {
        let list = self.list;
        let Some(lane) = list.lanes.get(&track) else { return };
        // drawn as a layer: a strip has no lines of a lane's own
        let layer = Layer {
            index: 1,
            count: 2,
            colour: self.colours.get(&track).copied(),
            heat_map: self.heat_maps.get(&track).copied(),
            ..Layer::default()
        };
        let colour = crate::series::layer_colour(self.theme, layer, 0, &[]);
        let clip = r.intersect(painter.clip_rect());
        let frame = Frame { rect: r, o, k: 1.0, pixels: PixelGrid::POINTS };
        match lane {
            LaneBody::Events(lane) => events(&painter.with_clip_rect(clip), &frame, (self.theme, colour), lane),
            LaneBody::Clips(lane) => {
                let mut mesh = Mesh::default();
                for (n, (on, _)) in lane.clips.iter().enumerate() {
                    if let Some((a, b)) = edit::span_along(axis, self.tiling.view, on.span.start(), on.span.end()) {
                        mesh.add_colored_rect(frame.rect(a, b.max(a + ITEM_MIN_PX), 0.0, frame.thick()), state(colour, n % 2 == 1));
                    }
                }
                painter.with_clip_rect(clip).add(mesh);
            }
            LaneBody::Series(_) | LaneBody::Heatmap(_) => {
                #[expect(clippy::cast_possible_truncation, reason = "a few points")]
                let pad = VALUE_PAD_PX as f32;
                let (rect, body) = match lane {
                    LaneBody::Series(lane) => (band(r, o, -pad, across_of(r, o) + 2.0 * pad), Body::Series(lane)),
                    LaneBody::Heatmap(lane) => (r, Body::Heatmap(lane)),
                    _ => return,
                };
                // a series' zero line ends with the tape (TL-311)
                let clip = match (&body, &self.tape) {
                    (Body::Series(_), Some(ends)) => crate::tape::inside(clip, (rect, o), ends),
                    _ => clip,
                };
                let surface = Surface {
                    track,
                    rect,
                    clip,
                    orientation: o,
                    body,
                    layer,
                    focus: None,
                    highlight: None,
                    filter: None,
                    kept: self.kept,
                };
                if let Some(p) = self.provider.as_deref_mut() {
                    p.surface(self.theme, &surface);
                }
                // a heat map is egui's own to draw; a series' texts have no room
                if matches!(body, Body::Heatmap(_)) {
                    crate::surface::paint_texts(&painter.with_clip_rect(clip), self.theme, &surface);
                }
            }
            LaneBody::Empty | LaneBody::Packets(_) | LaneBody::Icons(_) | LaneBody::Pictures(_) | LaneBody::Failed(_) => {}
        }
    }
}

/// `colour` of a state, one of every two that touch paler.
fn state(colour: Color32, pale: bool) -> Color32 {
    if pale { colour.gamma_multiply(STATE_ALPHA) } else { colour }
}

/// The items of `lane` across the whole of `f`, in `colour`; a warning and an error in theirs.
pub(super) fn events(painter: &Painter, f: &Frame, (theme, colour): (&Theme, Color32), lane: &EventLane) {
    let mut mesh = Mesh::default();
    for m in &lane.marks {
        let to = m.along1.max(m.along0 + ITEM_MIN_PX);
        mesh.add_colored_rect(f.rect(m.along0, to, 0.0, f.thick()), item(theme, colour, m));
    }
    painter.add(mesh);
}

/// The colour of `m` in a strip.
fn item(theme: &Theme, colour: Color32, m: &Mark) -> Color32 {
    let colour = match m.severity {
        Severity::Error => theme.colors.error,
        Severity::Warning => theme.colors.warn,
        Severity::Normal => colour,
    };
    match &m.glyph {
        #[expect(clippy::cast_possible_truncation, reason = "a share from 0 to 1")]
        Glyph::Group(g) => colour.gamma_multiply(ITEM_ALPHA + (1.0 - ITEM_ALPHA) * g.level as f32),
        Glyph::State { .. } => state(colour, m.ordinals.start % 2 == 1),
        Glyph::Instant { .. } | Glyph::Span => colour,
    }
}
