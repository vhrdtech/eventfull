//! Lanes folded to one line (TL-313): with the pointer on a lane's head its kind's icon turns into an arrow, in the
//! place of a group's chevron, and a click there folds the lane to a line of its name, its light and one value, or
//! opens it. The fold is the layout's; so are whether lanes fold at all and how high a folded one is.

use egui::{CursorIcon, Id, Pos2, Rect, Sense, Ui, WidgetInfo, WidgetType};
use eventfull_view::arrange::{LaneSize, Slot, SlotKind};
use eventfull_view::{LayoutOwned, Orientation};
use ve_theme::Tip;

use super::Content;
use super::lane_id::LaneId;
use crate::head::{Buttons, HeadIcon, HeadState};

/// Around the icon's box, how far the arrow takes the pointer, in points.
const ARROW_REACH_PX: f32 = 3.0;

/// A place of a lane's arrow, painted or not.
#[derive(Debug, Clone)]
struct Arrow {
    lane: LaneId,
    /// The lane's name.
    name: String,
    rect: Rect,
}

/// The arrows of this frame's heads.
#[derive(Default)]
pub(super) struct Folds {
    arrows: Vec<Arrow>,
}

/// What the heads read and leave of the folds in a frame.
pub(super) struct Pass<'a> {
    layout: &'a LayoutOwned,
    arrows: &'a mut Vec<Arrow>,
}

impl Folds {
    /// This frame's pass over the heads, the lanes folded as `layout` says; last frame's arrows let go.
    pub(super) fn pass<'a>(&'a mut self, layout: &'a LayoutOwned) -> Pass<'a> {
        self.arrows.clear();
        Pass { layout, arrows: &mut self.arrows }
    }

    /// Whether an arrow, painted or not, takes the pointer at `p`.
    pub(super) fn over(&self, p: Pos2) -> bool {
        self.arrows.iter().any(|a| a.rect.contains(p))
    }

    /// Takes the clicks on the arrows into `layout`. The lane whose arrow has the keyboard's focus, if one has.
    pub(super) fn frame(&self, ui: &Ui, layout: &mut LayoutOwned) -> Option<LaneId> {
        let mut focused = None;
        for Arrow { lane, name, rect } in &self.arrows {
            let folded = lane.folded(layout);
            let resp = ui.interact(*rect, ui.id().with(arrow_id(lane)), Sense::click());
            let label = if folded { format!("Open {name}") } else { format!("Fold {name}") };
            resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, &label));
            if resp.has_focus() {
                focused = Some(lane.clone());
            }
            if resp.clicked() {
                lane.set_folded(layout, !folded);
                ui.ctx().request_repaint();
            }
            let tip = if folded {
                Tip::new("Open the lane").text("To its full size.")
            } else {
                Tip::new("Fold the lane").text("To one line: its name, its light and one value.")
            };
            tip.show(resp.on_hover_cursor(CursorIcon::PointingHand));
        }
        focused
    }
}

/// The key of `lane`'s arrow.
fn arrow_id(lane: &LaneId) -> Id {
    lane.key("eventfull-lane-fold")
}

impl Pass<'_> {
    /// The icon in the kind's place of `lane`'s head, `icon` box: the arrow while the head's `buttons` show for the
    /// pointer or the keyboard (`reached`), else none. Keeps the arrow's place either way, for the keyboard.
    pub(super) fn arrow(&mut self, lane: &LaneId, name: &str, (icon, reached): (Rect, bool)) -> Option<HeadIcon> {
        if self.layout.lanes_stay_open {
            return None;
        }
        self.arrows.push(Arrow {
            lane: lane.clone(),
            name: name.to_owned(),
            rect: icon.expand(ARROW_REACH_PX),
        });
        let arrow = if lane.folded(self.layout) {
            HeadIcon::Unfold
        } else {
            HeadIcon::Fold
        };
        reached.then_some(arrow)
    }
}

/// The size of a folded lane with time along `o`, `px` as the layout says: no lane's own size moves it, and it takes
/// none of the lanes' spare room. With time down its head stands as high as one with a scale, for its name.
pub(super) fn size(px: u8, o: Orientation) -> LaneSize {
    LaneSize {
        across: f32::from(px),
        tall_head: o == Orientation::Vertical,
        grows: false,
        default_across: f32::from(px),
    }
}

impl Content<'_, '_> {
    /// The most pressing state of the lanes in the folded group of `slot`, its light at `light`; none where no lane has
    /// one.
    pub(super) fn folded_state(&mut self, slot: &Slot, light: Rect) -> Option<HeadState> {
        let mut top: Option<(HeadState, _)> = None;
        let mut lanes = Vec::with_capacity(slot.tracks().len());
        for &t in slot.tracks() {
            let (status, missing) = self.lane_status(t);
            let state = if self.expected.waiting(&self.list.tracks, t).is_some() {
                Some(HeadState::NoData)
            } else {
                HeadState::of(&status, missing)
            };
            lanes.push((t, state));
            if let Some(s) = state
                && top.as_ref().is_none_or(|(was, _)| s.rank() < was.rank())
            {
                top = Some((s, (t, status)));
            }
        }
        if let SlotKind::Group { key, .. } = &slot.kind {
            self.lights.group_lanes(key.clone(), lanes);
        }
        let (state, (t, status)) = top?;
        let name = self.list.tracks.get(t).map(|f| f.display.as_str());
        let name = name.or_else(|| self.expected.waiting(&self.list.tracks, t).map(super::expected::ExpectedLane::name));
        let mut lines = name.unwrap_or_default().to_owned();
        if status.top().is_none()
            && let Some(word) = state.short()
        {
            lines = format!("{lines}: {word}");
        }
        self.lights.group_painted(t, light, (status, state, lines));
        Some(state)
    }

    /// Whether the pointer or the keyboard is on a head whose buttons are `buttons`: an open info window alone shows
    /// them too, and leaves the kind's icon. Never while a lane's edge is held: a head shows one icon the whole drag.
    pub(super) fn reached(&self, ui: Option<&Ui>, lane: &LaneId, (rect, buttons): (Rect, Buttons)) -> bool {
        self.resizing.is_none()
            && buttons != Buttons::Hidden
            && (self.raising || self.held.contains(lane) || ui.is_some_and(|ui| ui.rect_contains_pointer(rect)))
    }
}
