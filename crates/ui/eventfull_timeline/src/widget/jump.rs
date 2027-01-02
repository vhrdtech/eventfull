//! A lane's jump buttons and keys (TL-27): while the pointer is near a lane's start or end along the axis, a button
//! there puts the cursor on the track's previous or next item (TL-297), and the view moves there, the zoom kept, when
//! it does not show it. `[` and `]` (the host's input map rebinds them, IX-11) do the same for the lane under the
//! pointer. A step counts from the cursor, or from the view's middle while the cursor is out of view; what an item is
//! on each lane kind is [eventfull_view::jump]'s. A lane with a filter has a second pair of buttons beside them, which go
//! to its matches (TL-387), by `Alt+[` and `Alt+]`. A button with nowhere to go shows disabled and its tooltip says why.

use egui::{CursorIcon, Pos2, Rect, Role, Sense, Shape, Stroke, Ui, Vec2, WidgetInfo, pos2, vec2};
use eventfull_store::{LaneTrack, TrackShape};
use eventfull_time::{FloatSecs, Moment};
use eventfull_view::filter::NoMatch;
use eventfull_view::time_text::clock_time;
use eventfull_view::{Direction, MomentSpan, Orientation, ViewState, WindowError};

use super::list::{Jump, JumpAsk};
use crate::theme::Theme;

/// How near a lane's start or end along the axis the pointer shows its button there, in points.
pub const JUMP_REACH_PX: f32 = 48.0;
/// A jump button's size, in points: a square this wide.
const BUTTON_PX: f32 = 18.0;
/// Between a jump button and its lane's end, in points.
const INSET_PX: f32 = 4.0;

/// The previous or the next jump.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum End {
    /// Back in time, at the lane's start.
    Before,
    /// On in time, at the lane's end.
    After,
}

/// The lane under the pointer, as its jumps need it.
#[derive(Debug, Clone, Copy)]
pub(super) struct JumpLane {
    /// Tells its buttons from other lanes'.
    pub id: egui::Id,
    /// The track its pointer reads: an overlay's active layer.
    pub track: LaneTrack,
    /// Its body on screen.
    pub body: Rect,
    /// What its jumps go between.
    pub stops: StopKind,
    /// Whether it has a filter, whose matches its other buttons go to.
    pub has_filter: bool,
}

/// What a button of a lane steps between.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Steps {
    /// What the lane shows.
    Stops,
    /// The matches of its filter.
    Matches,
}

/// What a lane's jumps go between, for their words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StopKind {
    /// The starts of items.
    Item,
    /// The starts and ends of spans.
    Span,
    /// The samples of a series.
    Sample,
    /// The time steps of a heat map.
    Column,
    /// The changes of a digital signal, and the ends of where it is not known.
    Change,
}

impl StopKind {
    /// Of a track stored as `shape`.
    pub(super) fn of(shape: Option<&TrackShape>) -> Self {
        match shape {
            Some(TrackShape::Series { .. }) => Self::Sample,
            Some(TrackShape::Grid { .. }) => Self::Column,
            Some(TrackShape::Events { spans: true, .. }) => Self::Span,
            Some(TrackShape::Events { .. }) | None => Self::Item,
        }
    }

    /// One of them in words.
    fn name(self) -> &'static str {
        match self {
            Self::Item => "item",
            Self::Span => "start or end",
            Self::Sample => "sample",
            Self::Column => "column",
            Self::Change => "change",
        }
    }

    /// What a press does: to the next one, or a step over many where they draw too close (`coarse`).
    fn press(self, end: End, coarse: bool) -> String {
        match (end, coarse) {
            (End::Before, false) => format!("Previous {}", self.name()),
            (End::After, false) => format!("Next {}", self.name()),
            (End::Before, true) => format!("A step back, to a {}", self.name()),
            (End::After, true) => format!("A step on, to a {}", self.name()),
        }
    }
}

/// One frame of the jumps of `lane`, from where the layout found them (`answer`): its buttons near the pointer, and
/// `[` and `]` while the timeline takes the `keys`. True when the view moved.
///
/// # Errors
///
/// A window the view refuses to move to.
pub(super) fn frame(
    ui: &Ui,
    (theme, name, point): (&Theme, &str, FloatSecs),
    view: &mut ViewState,
    (o, keys): (Orientation, bool),
    lane: Option<&JumpLane>,
    answer: Option<&Jump>,
) -> Result<bool, WindowError> {
    let Some(lane) = lane else { return Ok(false) };
    let mut go = None;
    let pointer = crate::window::hover_pos(ui);
    // a text field taking the keyboard keeps the keys
    let keys = keys && !ui.ctx().egui_wants_keyboard_input();
    // egui takes a press of `Alt+]` for `]` too: the chords of the matches first, also where they go nowhere
    let chords = [Steps::Matches, Steps::Stops].into_iter().flat_map(|s| [(s, End::Before), (s, End::After)]);
    let pressed = if keys {
        chords.into_iter().find(|(s, e)| crate::input::pressed(ui, key_id(*s, *e)))
    } else {
        None
    };
    let both = [Steps::Stops, Steps::Matches].into_iter().filter(|s| *s == Steps::Stops || lane.has_filter);
    for (steps, end) in both.flat_map(|s| [(s, End::Before), (s, End::After)]) {
        let target = match steps {
            Steps::Stops => target(lane, answer, view, end),
            Steps::Matches => match_target(lane, answer, view, end),
        };
        if pressed == Some((steps, end)) {
            go = target.as_ref().ok().copied();
        }
        if !pointer.is_some_and(|p| near(lane.body, o, end, p)) {
            continue;
        }
        let r = button_rect(lane.body, o, (steps, end));
        let id = ui.scope_id().with(("eventfull-lane-jump", lane.id, steps == Steps::Matches, end == End::After));
        let resp = ui.interact(r, id, Sense::click());
        let enabled = target.is_ok();
        let coarse = answer.and_then(|j| j.ends.as_ref().ok()).is_some_and(|n| n.coarse);
        let what = match (steps, end) {
            (Steps::Stops, _) => lane.stops.press(end, coarse),
            (Steps::Matches, End::Before) => "Previous match".to_owned(),
            (Steps::Matches, End::After) => "Next match".to_owned(),
        };
        resp.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, format!("{what} on {name}")));
        if enabled && resp.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        paint(ui, theme, (r, o), (steps, end), (enabled, resp.hovered()));
        let tip = match &target {
            Ok(t) => {
                let at = clock_time(view.clock(), t.floor(), Some(point));
                match crate::input::key_label(ui.ctx(), key_id(steps, end)) {
                    Some(key) => format!("{what} at {at} ({key})"),
                    None => format!("{what} at {at}"),
                }
            }
            Err(why) => why.clone(),
        };
        if resp.on_hover_text(tip).clicked()
            && let Ok(t) = target
        {
            go = Some(t);
        }
    }
    match go {
        Some(t) => view.reveal_moment(MomentSpan::instant(t)).map(|()| true),
        None => Ok(false),
    }
}

/// The widget key of the step of `end` in the host's input map (IX-11).
fn key_id(steps: Steps, end: End) -> &'static str {
    match (steps, end) {
        (Steps::Stops, End::Before) => "lanes.jump_before",
        (Steps::Stops, End::After) => "lanes.jump_after",
        (Steps::Matches, End::Before) => "nav.previous_match",
        (Steps::Matches, End::After) => "nav.next_match",
    }
}

/// Where the match of `lane`'s filter at `end` is, or why there is none.
fn match_target(lane: &JumpLane, answer: Option<&Jump>, view: &ViewState, end: End) -> Result<Moment, String> {
    let asked = JumpAsk::of(lane.track, view).map_err(|e| format!("No jumps: {e}"))?;
    let Some(j) = answer.filter(|j| j.ask == asked) else {
        return Err("Looking for this track's data around the view…".to_owned());
    };
    let dir = match end {
        End::Before => Direction::Backward,
        End::After => Direction::Forward,
    };
    let found = match &j.matches {
        Some(Ok(ends)) => ends.found_moment(dir).map(|(_, at)| at),
        Some(Err(why)) => Err(why.clone()),
        None => Err(NoMatch::NoFilter),
    };
    found.map_err(|why| why.to_string())
}

/// Where the jump of `end` on `lane` goes from [ViewState::step_from_moment], or why it goes nowhere.
fn target(lane: &JumpLane, answer: Option<&Jump>, view: &ViewState, end: End) -> Result<Moment, String> {
    let asked = JumpAsk::of(lane.track, view).map_err(|e| format!("No jumps: {e}"))?;
    let Some(j) = answer.filter(|j| j.ask == asked) else {
        return Err("Looking for this track's data around the view…".to_owned());
    };
    let n = j.ends.as_ref().map_err(|e| format!("No jumps: {e}"))?;
    let (to, side) = match end {
        End::Before => (n.before, "before"),
        End::After => (n.after, "after"),
    };
    let mark = if view.cursor_moment() == Some(asked.from) {
        "the cursor"
    } else {
        "the middle of the view"
    };
    to.ok_or_else(|| format!("No {} {side} {mark} on this track", lane.stops.name()))
}

/// Whether `p` lies in `body` within [JUMP_REACH_PX] of its `end` along the axis.
fn near(body: Rect, o: Orientation, end: End, p: Pos2) -> bool {
    if !body.contains(p) {
        return false;
    }
    let (along, lo, hi) = match o {
        Orientation::Horizontal => (p.x, body.left(), body.right()),
        Orientation::Vertical => (p.y, body.top(), body.bottom()),
    };
    match end {
        End::Before => along - lo <= JUMP_REACH_PX,
        End::After => hi - along <= JUMP_REACH_PX,
    }
}

/// The box of the button of `end` in a lane's `body`: inset from that end, centred across; one of matches further in.
pub(super) fn button_rect(body: Rect, o: Orientation, (steps, end): (Steps, End)) -> Rect {
    let c = body.center();
    let further = if steps == Steps::Matches { BUTTON_PX + INSET_PX } else { 0.0 };
    let half = BUTTON_PX / 2.0;
    let inset = INSET_PX + further + half;
    let centre = match (o, end) {
        (Orientation::Horizontal, End::Before) => pos2(body.left() + inset, c.y),
        (Orientation::Horizontal, End::After) => pos2(body.right() - inset, c.y),
        (Orientation::Vertical, End::Before) => pos2(c.x, body.top() + inset),
        (Orientation::Vertical, End::After) => pos2(c.x, body.bottom() - inset),
    };
    Rect::from_center_size(centre, vec2(BUTTON_PX, BUTTON_PX))
}

/// Paints a jump button in `r`: a raised square with a chevron towards its end, one of matches with a dot before the
/// chevron, faint while it goes nowhere and dark while the pointer is over it.
fn paint(ui: &Ui, theme: &Theme, (r, o): (Rect, Orientation), (steps, end): (Steps, End), (enabled, hovered): (bool, bool)) {
    let c = &theme.colors;
    let line = theme.sizes.hairline_px;
    let ink = match (enabled, hovered) {
        (false, _) => c.ink4,
        (true, true) => c.ink,
        (true, false) => c.ink2,
    };
    let painter = ui.painter();
    painter.rect(r, 3.0, c.raised, Stroke::new(line, c.line), egui::StrokeKind::Inside);
    let s = BUTTON_PX / 6.0;
    let sign = if end == End::Before { -1.0 } else { 1.0 };
    let (tip, wing) = match o {
        Orientation::Horizontal => (vec2(sign * s, 0.0), vec2(0.0, s * 1.6)),
        Orientation::Vertical => (vec2(0.0, sign * s), vec2(s * 1.6, 0.0)),
    };
    let is_match = steps == Steps::Matches;
    // the chevron makes room for the dot
    let m = r.center() + if is_match { tip * 0.6 } else { Vec2::ZERO };
    if is_match {
        painter.circle_filled(m - tip * 2.4, 1.75, ink);
    }
    let points = vec![m - tip - wing, m + tip, m - tip + wing];
    painter.add(Shape::line(points, Stroke::new(1.5, ink)));
}
