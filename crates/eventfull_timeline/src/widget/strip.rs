//! The strip of the lanes' heads in the widget (TL-314): which head is open beside it, and what a strip's head shows.

use egui::{Painter, Popup, Pos2, Rect, Ui};
use eventfull_core::ClockKey;
use eventfull_view::Orientation;
use eventfull_view::arrange::{Arrangement, HeadStep, RaisedOf, Slot, SlotKind};
use eventfull_view::status::LaneStatus;

use super::head::{icon, leaf, shape_icon};
use super::{Content, LaneId, organize, settings_open};
use crate::head::{self, HeadIcon, HeadState, LaneHead, Rail};
use crate::lane_view::COMMENTS_VIEW;
use crate::theme::Theme;
use crate::window;

/// What is open beside the strip, whatever slot it sits in.
#[derive(Debug, Clone, PartialEq)]
enum Open {
    /// The corner's full cells.
    Corner,
    /// A lane's head.
    Lane(LaneId),
    /// A clock's comb head.
    Clock(ClockKey),
}

impl Open {
    /// What the head of `slot` opens; none for a folded group's, which has all it shows in the strip.
    fn of(slot: &Slot) -> Option<Self> {
        match &slot.kind {
            SlotKind::Clock(key) => Some(Self::Clock(*key)),
            _ => LaneId::of(slot).map(Self::Lane),
        }
    }

    /// Where it is in `a`; none once its lane is gone.
    fn place(&self, a: &Arrangement) -> Option<RaisedOf> {
        match self {
            Self::Corner => Some(RaisedOf::Corner),
            _ => a.slots.iter().position(|s| Self::of(s).as_ref() == Some(self)).map(RaisedOf::Head),
        }
    }
}

/// The head open beside the strip: the one under the pointer or with the keyboard's focus.
#[derive(Debug, Default)]
pub(super) struct Strip {
    open: Option<Open>,
}

impl Strip {
    /// Opens beside the strip of `a`, drawn at `origin`, the head or the corner the pointer is on, else the one the
    /// keyboard's focus is in. What is open stays so while the pointer is on it, a button is held, or a popup it opened
    /// shows: with another timeline `active`, the popup is that one's (TL-316). Nothing is open while a lane is
    /// `dragging`.
    pub(super) fn frame(&mut self, ui: &Ui, (origin, a): (Pos2, &mut Arrangement), theme: &Theme, (dragging, active): (bool, bool)) {
        if !a.is_strip() || dragging {
            self.open = None;
            return;
        }
        let sizes = &theme.sizes;
        let widths = (sizes.header_narrow_px.0, sizes.header_px);
        let now = self.open.take().filter(|o| o.place(a).and_then(|of| a.raise(of, widths)).is_some());
        let shown = now.as_ref().and_then(|o| a.raise(o.place(a)?, widths)).map(|r| window::rect(origin, r.shown));
        let pressed = ui.input(|i| i.pointer.any_down());
        let at = window::hover_pos(ui);
        self.open = if pressed {
            now
        } else if let Some(over) = at.and_then(|p| under(a, p - origin)) {
            Some(over)
        } else if at.is_some_and(|p| shown.is_some_and(|r| r.contains(p))) || active && now.is_some() && popup(ui) {
            now
        } else {
            focused(ui, a).or(now.filter(|_| focus_in(ui, shown)))
        };
        a.raised = self.open.as_ref().and_then(|o| a.raise(o.place(a)?, widths));
    }
}

/// What the strip's cell at `p` from the window's corner opens; none past the strip.
fn under(a: &Arrangement, p: egui::Vec2) -> Option<Open> {
    let cells = a.corner_cells();
    if [cells.brand, cells.markers_head, cells.ruler_head].iter().any(|c| c.contains(p.x, p.y)) {
        return Some(Open::Corner);
    }
    a.visible_slots()
        .find(|(_, s)| s.head.contains(p.x, p.y) && a.head_clip_of(s).contains(p.x, p.y))
        .and_then(|(_, s)| Open::of(s))
}

/// Whether a menu or the settings, which a head or the corner opened, show.
fn popup(ui: &Ui) -> bool {
    let gear = ui.ctx().read_response(ui.id().with(window::SETTINGS_KEY));
    Popup::is_any_open(ui.ctx()) || gear.is_some_and(|g| settings_open(&g))
}

/// What the strip's cell with the keyboard's focus opens.
fn focused(ui: &Ui, a: &Arrangement) -> Option<Open> {
    let id = ui.ctx().memory(|m| m.focused())?;
    if id == ui.id().with(window::HEADS_KEY) {
        return Some(Open::Corner);
    }
    a.visible_slots()
        .filter_map(|(_, s)| LaneId::of(s))
        .find(|l| ui.id().with(l.key(organize::HEAD_KEY)) == id)
        .map(Open::Lane)
}

/// Whether the keyboard's focus is on a control inside `shown`.
fn focus_in(ui: &Ui, shown: Option<Rect>) -> bool {
    let id = ui.ctx().memory(|m| m.focused());
    let at = id.and_then(|id| ui.ctx().read_response(id)).map(|r| r.rect.center());
    shown.zip(at).is_some_and(|(r, p)| r.contains(p))
}

impl Content<'_, '_> {
    /// The head of `slot` at `rect` in the strip: the kind's icon, the name and the light, as far as the step shows
    /// them, with the rail of a project or of what is not saved.
    pub(super) fn strip_head(&mut self, painter: &Painter, slot: &Slot, (rect, o): (Rect, Orientation)) {
        let new = |icon, name| LaneHead { step: self.step, ..LaneHead::new(icon, name) };
        match &slot.kind {
            SlotKind::Clock(key) => {
                let name = self.clock_name(*key);
                head::paint(painter, self.theme, &new(HeadIcon::Clock, name), (rect, o));
            }
            SlotKind::View(id) => {
                let Some(name) = self.views.views.measured(id).map(|m| m.name.clone()) else {
                    return;
                };
                let icon = if id == COMMENTS_VIEW { HeadIcon::Comments } else { HeadIcon::View };
                head::paint(painter, self.theme, &new(icon, &name), (rect, o));
                self.views.record(id, Some(rect), None);
            }
            SlotKind::Track(t) => self.strip_track(painter, *t, (rect, o)),
            SlotKind::Group { .. } => {}
        }
    }

    /// The strip's head of track `t`, in the store or expected.
    fn strip_track(&mut self, painter: &Painter, t: eventfull_store::LaneTrack, (rect, o): (Rect, Orientation)) {
        let Some(facts) = self.list.tracks.get(t) else {
            let Some(e) = self.expected.waiting(&self.list.tracks, t) else {
                return;
            };
            let head = LaneHead {
                step: self.step,
                muted: true,
                state: Some(HeadState::NoData),
                ..LaneHead::new(shape_icon(e.shape), e.name())
            };
            let painted = head::paint(painter, self.theme, &head, (rect, o));
            let said = (LaneStatus::default(), Some(super::expected::NO_DATA));
            self.lights.painted(t, painted.grid.light, said);
            return;
        };
        let thick = match o {
            Orientation::Horizontal => rect.height(),
            Orientation::Vertical => rect.width(),
        };
        self.plan(t, thick);
        let (status, missing) = self.lane_status(t);
        let state = HeadState::of(&status, missing);
        let band = self.sources.band(t);
        let rail = match &band {
            _ if self.sources.unsaved().has(t) => Rail::Unsaved,
            Some((colour, _)) => Rail::Project(*colour),
            None => Rail::None,
        };
        let shows = (facts, self.list.words.get(&t));
        let icon = icon(self.pictures.has(t), self.parts.len(), self.list.lanes.get(&t), shows);
        let head = LaneHead {
            step: self.step,
            colour: self.colours.get(&t).map(|h| self.theme.colors.lane(h.colour)),
            state,
            rail,
            ..LaneHead::new(icon, leaf(facts))
        };
        let painted = head::paint(painter, self.theme, &head, (rect, o));
        if state.is_some() {
            self.lights.painted(t, painted.grid.light, (status, missing.then_some(super::head::MISSING_TIP)));
        }
    }

    /// Whether heads are a strip's now: not while a full head opens beside it.
    pub(super) fn in_strip(&self) -> bool {
        self.step != HeadStep::Full && !self.raising
    }
}
