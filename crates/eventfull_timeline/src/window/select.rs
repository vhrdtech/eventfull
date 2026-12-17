//! A primary drag over the lanes selects a range on the tracks it crosses, or scrubs the cursor (IX-2, TL-119); with a
//! shape tool picked, it draws a rectangle, a lasso or a free stroke over them (TL-207).

use egui::{PointerButton, Pos2, Ui};
use eventfull_time::{Rounding, Tick, TickSpan};
use eventfull_view::arrange::{Arrangement, Slot};
use eventfull_view::shape::{Band, Shape, ShapeKind, ShapePath};
use eventfull_view::{Orientation, Selection, ViewState, WindowError};

use super::{CURSOR_GRAB_PX, WindowInput, along_cursor};

/// What a plain primary drag on the lanes does; Ctrl (Cmd on a Mac) held does the other.
///
/// A drag on the ruler, or from the cursor's line, always scrubs; Shift extends the selection either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LaneDrag {
    /// Selects a range on the tracks it crosses, as in an audio or video editor.
    #[default]
    Select,
    /// Drags the cursor (a scrub).
    Scrub,
}

/// What the primary drag on the lanes in progress does, decided where it began.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Does {
    /// It scrubs the cursor.
    Scrub,
    /// It selects a range.
    Select,
    /// Something else has it: a drawing tool, or an edit's Alt-drag.
    Nothing,
}

/// A range drag's state from where it began.
#[derive(Debug, Clone)]
struct Drag {
    /// The end that stays.
    anchor: Tick,
    /// The slot it began on.
    slot: usize,
    /// The slot it is over now, kept while the pointer is outside the lanes.
    over: usize,
    /// What it extends: the selection before it with Shift, else nothing.
    base: Selection,
}

/// The tick under `p` on the view's clock.
fn tick_at(origin: Pos2, view: &ViewState, input: &WindowInput, p: Pos2) -> Result<Tick, WindowError> {
    let a = input.arrangement;
    let len = f64::from(a.along_len());
    let along = f64::from(a.along_at(p.x - origin.x, p.y - origin.y)).clamp(0.0, len);
    view.window().tick_at(view.clock(), input.axis.offset_at(along), Rounding::NearestEven)
}

/// What the primary drag on `lanes` does: decided when it starts and kept until it ends.
pub(super) fn does(ui: &Ui, origin: Pos2, view: &ViewState, input: &WindowInput, lanes: &egui::Response) -> Does {
    let key = ui.id().with("eventfull-window-lane-drag");
    if lanes.drag_started_by(PointerButton::Primary) {
        let a = input.arrangement;
        let near_line = ui
            .input(|i| i.pointer.press_origin())
            .zip(along_cursor(view, input))
            .is_some_and(|(p, c)| (c - f64::from(a.along_at(p.x - origin.x, p.y - origin.y))).abs() <= f64::from(CURSOR_GRAB_PX));
        let swap = ui.input(|i| i.modifiers.command);
        let does = match (input.lane_drag, near_line, swap) {
            (None, ..) => Does::Nothing,
            (Some(_), true, _) | (Some(LaneDrag::Scrub), false, false) | (Some(LaneDrag::Select), false, true) => Does::Scrub,
            (Some(LaneDrag::Select), false, false) | (Some(LaneDrag::Scrub), false, true) => Does::Select,
        };
        ui.data_mut(|d| d.insert_temp(key, does));
    }
    if !lanes.dragged_by(PointerButton::Primary) {
        return Does::Nothing;
    }
    ui.data(|d| d.get_temp::<Does>(key)).unwrap_or(Does::Nothing)
}

/// A range drag on `lanes` selects from where it began to the pointer, on the tracks of the slots between; with Shift
/// held as it began, it moves the far end of the range there was and adds those tracks. Whether the selection changed.
///
/// # Errors
///
/// A tick the view's clock does not reach.
pub(super) fn drag(ui: &Ui, origin: Pos2, view: &mut ViewState, input: &WindowInput, lanes: &egui::Response) -> Result<bool, WindowError> {
    let key = ui.id().with("eventfull-window-range-drag");
    let a = input.arrangement;
    let slot_at = |p: Pos2| a.slot_across(p.x - origin.x, p.y - origin.y);
    if lanes.drag_started_by(PointerButton::Primary) {
        let Some(p) = ui.input(|i| i.pointer.press_origin()) else {
            return Ok(false);
        };
        let Some(slot) = slot_at(p) else {
            return Ok(false);
        };
        let at = tick_at(origin, view, input, p)?;
        let shift = ui.input(|i| i.modifiers.shift);
        let base = if shift { view.selection().clone() } else { Selection::default() };
        let anchor = base.range().map_or(at, |r| far_end(r, at));
        ui.data_mut(|d| d.insert_temp(key, Drag { anchor, slot, over: slot, base }));
    }
    let Some(mut drag) = ui.data(|d| d.get_temp::<Drag>(key)) else {
        return Ok(false);
    };
    let Some(p) = lanes.interact_pointer_pos() else {
        return Ok(false);
    };
    drag.over = slot_at(p).unwrap_or(drag.over);
    let to = tick_at(origin, view, input, p)?;
    let span = TickSpan::new(drag.anchor.min(to), drag.anchor.max(to)).expect("the earlier tick comes first");
    let (lo, hi) = (drag.slot.min(drag.over), drag.slot.max(drag.over));
    let crossed = a.slots.get(lo..=hi).into_iter().flatten().flat_map(|s| s.tracks().iter().copied());
    let base = &drag.base;
    let selection = if base.range().is_some() && base.tracks().is_none() {
        base.with_range(span)
    } else {
        base.with_range_on(span, base.tracks().unwrap_or_default().iter().copied().chain(crossed.map(|l| l.track)))
    };
    ui.data_mut(|d| d.insert_temp(key, drag));
    if *view.selection() == selection {
        return Ok(false);
    }
    view.select(selection);
    Ok(true)
}

/// The end of `r` farther from `t`: the one a Shift-drag keeps.
fn far_end(r: TickSpan, t: Tick) -> Tick {
    if t.0.abs_diff(r.start().0) <= t.0.abs_diff(r.end().0) {
        r.end()
    } else {
        r.start()
    }
}

/// Points across the lanes' content of screen point `p`, the window drawn at `origin`: its scroll added, so a scroll
/// during a drag keeps what it drew.
fn content_across(a: &Arrangement, origin: Pos2, p: Pos2) -> f64 {
    let across = match a.orientation {
        Orientation::Horizontal => p.y - origin.y,
        Orientation::Vertical => p.x - origin.x,
    };
    f64::from(across + a.scroll.offset)
}

/// The bands of the tracks' own lanes on screen, in the points [content_across] counts; a group's row takes none, its
/// members' items being marked on their own lanes.
pub(super) fn bands(a: &Arrangement) -> Vec<Band> {
    let ends = |s: &Slot| match a.orientation {
        Orientation::Horizontal => (s.body.y0, s.body.y1),
        Orientation::Vertical => (s.body.x0, s.body.x1),
    };
    a.visible_slots()
        .filter_map(|(_, s)| {
            let (a0, a1) = ends(s);
            let across = (f64::from(a0 + a.scroll.offset), f64::from(a1 + a.scroll.offset));
            s.track().map(|lane| Band { track: lane.track, across })
        })
        .collect()
}

/// A shape drag on `lanes` draws a `kind` shape from where it began; the shape over the lanes on screen when the path
/// moved this frame, in fractions of each lane (TL-207).
///
/// # Errors
///
/// A tick the view's clock does not reach.
pub(super) fn shape_drag(
    ui: &Ui,
    origin: Pos2,
    view: &ViewState,
    input: &WindowInput,
    (lanes, kind): (&egui::Response, ShapeKind),
) -> Result<Option<Shape>, WindowError> {
    let key = ui.id().with("eventfull-window-shape-drag");
    let a = input.arrangement;
    if lanes.drag_started_by(PointerButton::Primary) {
        let Some(p) = ui.input(|i| i.pointer.press_origin()) else {
            return Ok(None);
        };
        let at = tick_at(origin, view, input, p)?;
        ui.data_mut(|d| d.insert_temp(key, ShapePath::new(kind, at, content_across(a, origin, p))));
    }
    let Some(mut path) = ui.data(|d| d.get_temp::<ShapePath>(key)) else {
        return Ok(None);
    };
    let Some(p) = lanes.interact_pointer_pos() else {
        return Ok(None);
    };
    let before = path.clone();
    path.to(tick_at(origin, view, input, p)?, content_across(a, origin, p));
    if path == before && !lanes.drag_started_by(PointerButton::Primary) {
        return Ok(None);
    }
    let shape = path.shape(bands(a));
    ui.data_mut(|d| d.insert_temp(key, path));
    Ok(shape)
}
