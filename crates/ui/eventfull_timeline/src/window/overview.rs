//! The overview's window box under the pointer: a drag inside it pans, a drag of either end moves that end (a zoom
//! about the other), a click beside it centres the window there. A double click fits the data's whole span, a right
//! click lists the widths of the width button's menu.

use egui::{CursorIcon, PointerButton, Pos2, Rect, Sense, Ui};
use eventfull_time::FloatSecs;
use eventfull_view::arrange::OverviewScale;
use eventfull_view::{Orientation, ViewState, Viewport, WindowError};

use super::width::{WidthMenu, WidthPick};
use super::{WindowInput, along_of, rect};
use crate::theme::Theme;

/// Points either side of a box end that grab it.
const END_GRAB_PX: f32 = 4.0;
/// A box shorter than this takes no end drags, only a pan.
const ENDS_FROM_PX: f32 = 3.0 * END_GRAB_PX;
/// The accessible label of the strip.
pub const OVERVIEW_LABEL: &str = "overview";

/// What a drag on the strip holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Grab {
    /// The box: the window pans.
    Body,
    /// The box's start: the window's start moves, its end stays.
    Start,
    /// The box's end: the window's end moves, its start stays.
    End,
}

/// A drag under way: what it holds, at the scale of its press. The strip's own scale changes while the window moves
/// past the run; the drag's does not, so the pointer back where it was brings the window back.
#[derive(Debug, Clone, Copy)]
struct Held {
    grab: Grab,
    per_px: FloatSecs,
}

/// The strip's response: a drag, a click or its menu moves `view`'s window over `input.run`.
///
/// # Errors
///
/// A window the view refuses to move or zoom to.
pub(super) fn pointer(ui: &Ui, (origin, theme): (Pos2, &Theme), view: &mut ViewState, input: &WindowInput) -> Result<(), WindowError> {
    let a = input.arrangement;
    let strip = rect(origin, a.overview);
    let (Some(run), Some(vp)) = (input.run, Viewport::new(f64::from(a.along_len()))) else {
        return Ok(());
    };
    let o = if a.overview_down {
        Orientation::Vertical
    } else {
        Orientation::Horizontal
    };
    let Some(scale) = OverviewScale::new(view, run, along_of(o, strip.size())) else {
        return Ok(());
    };
    let map = StripMap { strip, o, scale };
    let resp = ui.interact(strip, ui.scope_id().with("eventfull-overview"), Sense::click_and_drag());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Unknown, true, OVERVIEW_LABEL));
    if let Some(pick) = WidthMenu::of(view, input.fits).context_menu(&resp, theme) {
        return pick.apply(view, input.fits);
    }
    let key = ui.scope_id().with("eventfull-overview-grab");
    if resp.drag_started_by(PointerButton::Primary)
        && let Some(p) = ui.input(|i| i.pointer.press_origin())
    {
        let at = map.along(p);
        let grab = map.grab(at);
        if grab.is_none() {
            // a drag from beside the box takes the box there first
            map.centre_at(view, at)?;
        }
        let held = Held { grab: grab.unwrap_or(Grab::Body), per_px: scale.per_px() };
        ui.data_mut(|d| d.insert_temp(key, held));
    }
    let hovered = resp.hover_pos().map(|p| map.grab(map.along(p)));
    if resp.dragged_by(PointerButton::Primary) {
        if let Some(held) = ui.data(|d| d.get_temp::<Held>(key)) {
            held.moved(view, vp, f64::from(along_of(o, resp.drag_delta())))?;
            ui.ctx().set_cursor_icon(map.icon(Some(held.grab), true));
        }
    } else if let Some(g) = hovered {
        ui.ctx().set_cursor_icon(map.icon(g, false));
    }
    if resp.double_clicked_by(PointerButton::Primary) {
        return WidthPick::All.apply(view, input.fits);
    }
    if resp.clicked()
        && let Some(p) = resp.interact_pointer_pos()
        && map.grab(map.along(p)).is_none()
    {
        map.centre_at(view, map.along(p))?;
    }
    Ok(())
}

/// The strip on screen and its scale.
struct StripMap {
    strip: Rect,
    /// How time runs along it.
    o: Orientation,
    scale: OverviewScale,
}

impl StripMap {
    /// Points along the strip of `p`.
    fn along(&self, p: Pos2) -> f32 {
        along_of(self.o, p - self.strip.min)
    }

    /// What a press at `at` along the strip grabs; none beside the box.
    fn grab(&self, at: f32) -> Option<Grab> {
        let (b0, b1) = self.scale.window();
        if b1 - b0 >= ENDS_FROM_PX {
            if (at - b0).abs() <= END_GRAB_PX {
                return Some(Grab::Start);
            }
            if (at - b1).abs() <= END_GRAB_PX {
                return Some(Grab::End);
            }
        }
        (b0..=b1).contains(&at).then_some(Grab::Body)
    }

    /// The pointer's look over `grab`, or beside the box with none.
    fn icon(&self, grab: Option<Grab>, dragging: bool) -> CursorIcon {
        match (grab, dragging) {
            (Some(Grab::Start | Grab::End), _) => match self.o {
                Orientation::Horizontal => CursorIcon::ResizeHorizontal,
                Orientation::Vertical => CursorIcon::ResizeVertical,
            },
            (Some(Grab::Body), true) => CursorIcon::Grabbing,
            (Some(Grab::Body), false) => CursorIcon::Grab,
            (None, _) => CursorIcon::PointingHand,
        }
    }

    /// Pans the window so its middle is at `at` points along the strip.
    fn centre_at(&self, view: &mut ViewState, at: f32) -> Result<(), WindowError> {
        let w = view.window();
        view.pan(self.scale.offset_at(at) - w.center())
    }
}

impl Held {
    /// Moves what it holds by `d` points along the strip.
    fn moved(&self, view: &mut ViewState, vp: Viewport, d: f64) -> Result<(), WindowError> {
        if d == 0.0 {
            return Ok(());
        }
        let ds = self.per_px * d;
        let span = view.window().span();
        match self.grab {
            Grab::Body => view.pan(ds),
            Grab::Start | Grab::End => {
                let new_span = if self.grab == Grab::Start { span - ds } else { span + ds };
                // an end dragged past the other, or closer than a point of the strip, stops there
                if new_span.get() <= self.per_px.get() {
                    return Ok(());
                }
                let about = if self.grab == Grab::Start { vp.len_px() } else { 0.0 };
                view.zoom_about_px(about, span.get() / new_span.get(), vp)
            }
        }
    }
}
