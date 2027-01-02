//! A primary drag over the lanes selects a range on the tracks it crosses, or scrubs the cursor (IX-2, TL-119); with a
//! shape tool picked, it draws a rectangle, a lasso or a free stroke over them (TL-207). A drag from inside the selection
//! moves it along time, one from an end of its range moves that end (TL-295).

use egui::{CursorIcon, Modifiers, PointerButton, Pos2, Rect, Ui};
use eventfull_time::{Clock, FloatSecs, Moment, Rounding, Tick};
use eventfull_view::arrange::{Arrangement, Slot};
use eventfull_view::shape::{Band, Shape, ShapeKind, ShapePath, meets_rect, shifted};
use eventfull_view::{MomentSpan, Orientation, Selection, TimeAxis, ViewState, Window, WindowError};

use super::{CURSOR_GRAB_PX, WindowInput, along_cursor, hover_pos, rect};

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
    /// It draws this shape: the tool as the drag began, whatever the host sets while it lasts.
    Draw(ShapeKind),
    /// It moves the selection along time.
    Move,
    /// It moves the start of the selected range.
    MoveStart,
    /// It moves the end of the selected range.
    MoveEnd,
    /// Something else has it: a drawing tool, or an edit's Alt-drag.
    Nothing,
}

/// Points either side of an end of the selected range that grab it.
const END_GRAB_PX: f64 = 4.0;

/// The outline of the selected shape's piece on one lane, on screen: a drag from inside it moves the shape (TL-295).
#[derive(Debug, Clone)]
pub struct Outline {
    /// Its points on the screen.
    pub points: Vec<Pos2>,
    /// The part of its lane it is drawn in.
    pub clip: Rect,
}

/// A move's state from where it began.
#[derive(Debug, Clone)]
struct Moving {
    /// The selection as it was.
    base: Selection,
    /// The place the pointer took it at.
    from: Moment,
}

/// A range drag's state from where it began.
#[derive(Debug, Clone)]
struct Drag {
    /// The end that stays.
    anchor: Moment,
    /// The slot it began on.
    slot: usize,
    /// The slot it is over now, kept while the pointer is outside the lanes.
    over: usize,
    /// What it extends: the selection before it with Shift, else nothing.
    base: Selection,
}

/// A window's lanes as drawn: where a point on the screen lies in time and across them.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Ground<'a> {
    /// Where the window is drawn.
    pub(crate) origin: Pos2,
    /// Where its parts sit.
    pub(crate) a: &'a Arrangement,
    /// The axis along the lanes.
    pub(crate) axis: &'a TimeAxis,
    /// The window of time the axis shows.
    pub(crate) window: Window,
    /// The view's clock.
    pub(crate) clock: &'a Clock,
}

impl<'a> Ground<'a> {
    fn of(origin: Pos2, view: &'a ViewState, input: &WindowInput<'a>) -> Self {
        Self {
            origin,
            a: input.arrangement,
            axis: input.axis,
            window: view.window(),
            clock: view.clock(),
        }
    }

    /// The tick under `p`, held to the lanes' ends.
    fn tick_at(&self, p: Pos2) -> Result<Tick, WindowError> {
        let len = f64::from(self.a.along_len());
        let along = f64::from(self.a.along_at(p.x - self.origin.x, p.y - self.origin.y)).clamp(0.0, len);
        self.window.tick_at(self.clock, self.axis.offset_at(along), Rounding::NearestEven)
    }

    /// The shape a drag of the `kind` tool through `points` draws, in fractions of each lane; none where it crosses
    /// none.
    pub(crate) fn shape(&self, kind: ShapeKind, points: &[Pos2]) -> Result<Option<Shape>, WindowError> {
        let Some((first, rest)) = points.split_first() else {
            return Ok(None);
        };
        let mut path = ShapePath::new(kind, self.tick_at(*first)?, content_across(self.a, self.origin, *first));
        for p in rest {
            path.to(self.tick_at(*p)?, content_across(self.a, self.origin, *p));
        }
        Ok(path.shape(bands(self.a)))
    }
}

/// The tick under `p` on the view's clock.
pub(super) fn tick_at(origin: Pos2, view: &ViewState, input: &WindowInput, p: Pos2) -> Result<Tick, WindowError> {
    Ground::of(origin, view, input).tick_at(p)
}

/// The place under `p` on the view's clock, held to the lanes' ends: a tick of the finest clock shown that the zoom tells
/// apart (TL-396).
pub(super) fn moment_at(origin: Pos2, view: &ViewState, input: &WindowInput, p: Pos2) -> Result<Moment, WindowError> {
    view.free_moment(offset_at(origin, input, p), FloatSecs::of(input.axis.s_per_px()))
}

/// The place under `p` itself, held to the lanes' ends: on no clock's tick.
pub(super) fn under(origin: Pos2, view: &ViewState, input: &WindowInput, p: Pos2) -> Result<Moment, WindowError> {
    view.moment_at(offset_at(origin, input, p))
}

/// The time from the axis' anchor under `p`, held to the lanes' ends.
fn offset_at(origin: Pos2, input: &WindowInput, p: Pos2) -> FloatSecs {
    let a = input.arrangement;
    let along = f64::from(a.along_at(p.x - origin.x, p.y - origin.y)).clamp(0.0, f64::from(a.along_len()));
    input.axis.offset_at(along)
}

/// What a drag from `p` takes of the selection: an end of its range, else the whole of it; none beside it. A selected
/// range is taken where it is washed and only by the range tool, a shape inside its outline by any tool.
fn taken(origin: Pos2, view: &ViewState, input: &WindowInput, p: Pos2) -> Option<Does> {
    let selection = view.selection();
    if let Some(shape) = selection.shape() {
        let near = f64::from(CURSOR_GRAB_PX);
        let at = [f64::from(p.x), f64::from(p.y)];
        let (r0, r1) = (at.map(|v| v - near), at.map(|v| v + near));
        let on = |o: &Outline| {
            let points: Vec<[f64; 2]> = o.points.iter().map(|q| [f64::from(q.x), f64::from(q.y)]).collect();
            o.clip.contains(p) && meets_rect(&points, shape.kind().closed(), r0, r1)
        };
        return input.outlines.iter().any(on).then_some(Does::Move);
    }
    let range = selection.range_moments().filter(|_| input.tool.kind().is_none())?;
    let a = input.arrangement;
    let washed = selection.tracks().is_none()
        || a.visible_slots()
            .any(|(_, s)| rect(origin, s.body).contains(p) && s.tracks().iter().any(|t| selection.covers(input.track_of(*t))));
    if !washed {
        return None;
    }
    let along = f64::from(a.along_at(p.x - origin.x, p.y - origin.y));
    let axis = input.axis;
    let (s0, s1) = (
        axis.offset_of_moment(view.clock(), range.start())?,
        axis.offset_of_moment(view.clock(), range.end())?,
    );
    let (a0, a1) = (axis.along_clamped(s0), axis.along_clamped(s1));
    // an end past the window is not on screen to take
    let shows = |s: FloatSecs| (axis.start().get()..=axis.end().get()).contains(&s.get());
    // a narrow range keeps its middle third to move it by
    let inner = ((a1 - a0) / 3.0).clamp(0.0, END_GRAB_PX);
    if shows(s0) && (a0 - END_GRAB_PX..=a0 + inner).contains(&along) {
        return Some(Does::MoveStart);
    }
    if shows(s1) && (a1 - inner..=a1 + END_GRAB_PX).contains(&along) {
        return Some(Does::MoveEnd);
    }
    (a0..=a1).contains(&along).then_some(Does::Move)
}

/// What a primary drag from `p` does with `modifiers` held.
fn does_at(origin: Pos2, view: &ViewState, input: &WindowInput, (p, modifiers): (Pos2, Modifiers)) -> Does {
    let Some(plain) = input.lane_drag else {
        return Does::Nothing;
    };
    let a = input.arrangement;
    let selects = (plain == LaneDrag::Select) != modifiers.command;
    let taken = (selects && !modifiers.shift).then(|| taken(origin, view, input, p)).flatten();
    let select = input.tool.kind().map_or(Does::Select, Does::Draw);
    let near_line = || {
        along_cursor(view, input)
            .is_some_and(|c| (c - f64::from(a.along_at(p.x - origin.x, p.y - origin.y))).abs() <= f64::from(CURSOR_GRAB_PX))
    };
    match taken {
        // the cursor often stands at the range's start, after a play of it: the ruler still scrubs it there
        Some(end @ (Does::MoveStart | Does::MoveEnd)) => end,
        _ if near_line() => Does::Scrub,
        Some(whole) => whole,
        None if selects => select,
        None => Does::Scrub,
    }
}

/// What the primary drag on `lanes` does: decided when it starts and kept until it ends. The pointer shows what a drag
/// would take of the selection, and what one moves.
pub(super) fn does(ui: &Ui, origin: Pos2, view: &ViewState, input: &WindowInput, lanes: &egui::Response) -> Does {
    let key = ui.scope_id().with("eventfull-window-lane-drag");
    let modifiers = ui.input(|i| i.modifiers);
    if lanes.drag_started_by(PointerButton::Primary) {
        let does = ui
            .input(|i| i.pointer.press_origin())
            .map_or(Does::Nothing, |p| does_at(origin, view, input, (p, modifiers)));
        ui.data_mut(|d| d.insert_temp(key, does));
    }
    let dragged = lanes.dragged_by(PointerButton::Primary);
    let does = if dragged {
        ui.data(|d| d.get_temp::<Does>(key)).unwrap_or(Does::Nothing)
    } else {
        Does::Nothing
    };
    let shown = if dragged {
        does
    } else if lanes.hovered() && !ui.input(|i| i.pointer.any_down()) {
        hover_pos(ui).map_or(Does::Nothing, |p| does_at(origin, view, input, (p, modifiers)))
    } else {
        Does::Nothing
    };
    match shown {
        Does::Move => ui.ctx().set_cursor_icon(if dragged { CursorIcon::Grabbing } else { CursorIcon::Grab }),
        Does::MoveStart | Does::MoveEnd => ui.ctx().set_cursor_icon(match input.arrangement.orientation {
            Orientation::Horizontal => CursorIcon::ResizeHorizontal,
            Orientation::Vertical => CursorIcon::ResizeVertical,
        }),
        Does::Scrub | Does::Select | Does::Draw(_) | Does::Nothing => {}
    }
    does
}

/// A drag that took the selection moves it along time as `does` says, by as much as the pointer moved: the whole of it,
/// its length kept, or one end of its range, past the other too. Its tracks and items stay. Whether the selection
/// changed, and a shape where it moved to, for the host to select by what it covers there (TL-295).
///
/// # Errors
///
/// A tick the view's clock does not reach.
pub(super) fn move_drag(
    ui: &Ui,
    origin: Pos2,
    view: &mut ViewState,
    input: &WindowInput,
    (lanes, does): (&egui::Response, Does),
) -> Result<(bool, Option<Shape>), WindowError> {
    let key = ui.scope_id().with("eventfull-window-selection-move");
    if lanes.drag_started_by(PointerButton::Primary)
        && let Some(p) = ui.input(|i| i.pointer.press_origin())
    {
        let moving = Moving {
            base: view.selection().clone(),
            from: moment_at(origin, view, input, p)?,
        };
        ui.data_mut(|d| d.insert_temp(key, moving));
    }
    let Some((moving, p)) = ui.data(|d| d.get_temp::<Moving>(key)).zip(lanes.interact_pointer_pos()) else {
        return Ok((false, None));
    };
    let to = moment_at(origin, view, input, p)?;
    let by = to.floor().0.saturating_sub(moving.from.floor().0);
    let base = &moving.base;
    if let Some(shape) = base.shape() {
        let moved = shape.moved(by).filter(|s| view.selection().shape() != Some(s));
        return Ok((false, moved));
    }
    let Some(range) = base.range_moments() else {
        return Ok((false, None));
    };
    let Some(span) = moved_range(range, (moving.from, to), does) else {
        return Ok((false, None));
    };
    let selection = match base.tracks() {
        Some(tracks) => base.with_range_on_moments(span, tracks.iter().copied()),
        None => base.with_range_moments(span),
    };
    if *view.selection() == selection {
        return Ok((false, None));
    }
    view.select(selection);
    Ok((true, None))
}

/// `range` moved as `does` says by as much as the pointer moved, `from` one place `to` another; none where it would leave
/// the clock, or where no exact place holds it: the selection stays then.
fn moved_range(range: MomentSpan, (from, to): (Moment, Moment), does: Does) -> Option<MomentSpan> {
    if let (Some(whole), Some(from), Some(to)) = (range.whole(), from.tick(), to.tick()) {
        let by = to.0.saturating_sub(from.0);
        let moved = |t: Tick| Moment::at(Tick(t.0.saturating_add(by)));
        return match does {
            Does::MoveStart => Some(MomentSpan::between(moved(whole.start()), range.end())),
            Does::MoveEnd => Some(MomentSpan::between(range.start(), moved(whole.end()))),
            _ => shifted(whole, by).map(MomentSpan::from),
        };
    }
    let by = to.checked_since(from).ok()?;
    let moved = |m: Moment| m.checked_add(by).ok();
    match does {
        Does::MoveStart => Some(MomentSpan::between(moved(range.start())?, range.end())),
        Does::MoveEnd => Some(MomentSpan::between(range.start(), moved(range.end())?)),
        _ => MomentSpan::new(moved(range.start())?, moved(range.end())?),
    }
}

/// A range drag on `lanes` selects from where it began to the pointer, on the tracks of the slots between; with Shift
/// held as it began, it moves the far end of the range there was and adds those tracks. Whether the selection changed.
///
/// # Errors
///
/// A tick the view's clock does not reach.
pub(super) fn drag(ui: &Ui, origin: Pos2, view: &mut ViewState, input: &WindowInput, lanes: &egui::Response) -> Result<bool, WindowError> {
    let key = ui.scope_id().with("eventfull-window-range-drag");
    let a = input.arrangement;
    let slot_at = |p: Pos2| a.slot_across(p.x - origin.x, p.y - origin.y);
    if lanes.drag_started_by(PointerButton::Primary) {
        let Some(p) = ui.input(|i| i.pointer.press_origin()) else {
            return Ok(false);
        };
        let Some(slot) = slot_at(p) else {
            return Ok(false);
        };
        let at = moment_at(origin, view, input, p)?;
        let shift = ui.input(|i| i.modifiers.shift);
        let base = if shift { view.selection().clone() } else { Selection::default() };
        let anchor = base.range_moments().map_or(at, |r| r.far_end(at));
        ui.data_mut(|d| d.insert_temp(key, Drag { anchor, slot, over: slot, base }));
    }
    let Some(mut drag) = ui.data(|d| d.get_temp::<Drag>(key)) else {
        return Ok(false);
    };
    let Some(p) = lanes.interact_pointer_pos() else {
        return Ok(false);
    };
    drag.over = slot_at(p).unwrap_or(drag.over);
    let span = MomentSpan::between(drag.anchor, moment_at(origin, view, input, p)?);
    let (lo, hi) = (drag.slot.min(drag.over), drag.slot.max(drag.over));
    let crossed = a.slots.get(lo..=hi).into_iter().flatten().flat_map(|s| s.tracks().iter().copied());
    let base = &drag.base;
    let selection = if base.range().is_some() && base.tracks().is_none() {
        base.with_range_moments(span)
    } else {
        base.with_range_on_moments(span, base.tracks().unwrap_or_default().iter().copied().chain(crossed.map(|l| input.track_of(l))))
    };
    ui.data_mut(|d| d.insert_temp(key, drag));
    if *view.selection() == selection {
        return Ok(false);
    }
    view.select(selection);
    Ok(true)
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
    let key = ui.scope_id().with("eventfull-window-shape-drag");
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
