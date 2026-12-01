//! The window's chrome over an [Arrangement], with time running across or down.
//!
//! Toolbar with the orientation switch, ruler, marker column, lane and group heads, cursor and selection across the
//! lanes, overview strip, readout bar, the "+N cols" hint and the scroll bar.
//!
//! The lanes themselves come from the host through [LaneContent]: an event, series or packet lane paints its head and
//! body into the rects the arrangement gives it, in the window's orientation. [show] paints and takes the input of one
//! frame: the switch, the ruler style, folding a group, the wheel, a drag along time, a click for the cursor.

mod chrome;

use egui::{Painter, PointerButton, Pos2, Rect, Sense, Ui, pos2};
use eventfull_time::{Rounding, Tick, TickSpan};
use eventfull_view::arrange::{self, Area, Arrangement, Hit, ReadoutField, Slot, Wheel, WheelAction};
use eventfull_view::ruler::{DateStyle, LabelFit, RulerInput, RulerLayout, RulerStyle};
use eventfull_view::{GroupKeyOwned, Orientation, Spans, TimeAxis, ViewState, Viewport, WindowError};

use crate::ruler;
use crate::theme::Theme;

/// What fills the lanes: the host's lane painters.
pub trait LaneContent {
    /// Paints the head cell of `slot`, a track's lane or a clock lane group's comb.
    fn head(&mut self, painter: &Painter, slot: &Slot, rect: Rect, o: Orientation);
    /// Called once a frame after every lane's background and before the first [Self::body], with the lanes' clip:
    /// where a pass that draws every body at once puts its shape. Nothing by default.
    fn bodies(&mut self, painter: &Painter) {
        let _ = painter;
    }
    /// Paints the body of `slot` along `axis`: a track's lane, a group's summary, or a clock's comb.
    fn body(&mut self, painter: &Painter, slot: &Slot, rect: Rect, o: Orientation, axis: &TimeAxis);
    /// Paints the overview strip's content inside `rect`, along its length; nothing by default (TL-51).
    fn overview(&mut self, painter: &Painter, rect: Rect, o: Orientation) {
        let _ = (painter, rect, o);
    }
}

/// A numbered point marker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Marker<'a> {
    /// Where it stands.
    pub tick: Tick,
    /// Its number (MRK-2).
    pub number: u32,
    /// Its name, shown in the marker column when it shows names.
    pub name: &'a str,
}

/// What a window shows besides its lanes.
#[derive(Clone, Copy)]
pub struct WindowInput<'a> {
    /// Where its parts sit.
    pub arrangement: &'a Arrangement,
    /// The time axis along the lanes, as long as [Arrangement::along_len].
    pub axis: &'a TimeAxis,
    /// The project's name in the toolbar.
    pub title: &'a str,
    /// The reference clock's name in the ruler's head ("host · 1 ns").
    pub clock_name: &'a str,
    /// Point markers.
    pub markers: &'a [Marker<'a>],
    /// Stretches with data, solid on the ruler's spine.
    pub data: &'a Spans,
    /// Idle stretches.
    pub idle: &'a Spans,
    /// The run's extent, for the overview strip's window box.
    pub run: Option<TickSpan>,
    /// The readout bar's fields after the view's own ("in view", "selected").
    pub readout: &'a [ReadoutField],
}

/// What one frame of a window did.
#[derive(Debug, Clone)]
pub struct WindowResponse {
    /// The ruler as laid out this frame.
    pub ruler: RulerLayout,
    /// The toolbar's switch picked this orientation (S1).
    pub orientation: Option<Orientation>,
    /// The ruler's head picked this style (S2).
    pub ruler_style: Option<RulerStyle>,
    /// A group head was clicked: fold or unfold it.
    pub toggled: Option<GroupKeyOwned>,
    /// What the pointer is over.
    pub hover: Option<Hit>,
    /// What a click on the lanes hit this frame; the cursor moved there too.
    pub clicked: Option<Hit>,
}

/// An [Area] of the arrangement as a screen rect from `origin`.
pub fn rect(origin: Pos2, a: Area) -> Rect {
    Rect::from_min_max(pos2(origin.x + a.x0, origin.y + a.y0), pos2(origin.x + a.x1, origin.y + a.y1))
}

/// The arrangement's sizes for orientation `o` from `theme`.
pub fn sizes(theme: &Theme, o: Orientation) -> arrange::Sizes {
    let s = &theme.sizes;
    let style = |st| ruler::thickness(theme, st, o);
    let (comb, column) = match o {
        Orientation::Horizontal => (s.clock_comb_px, s.lane_small_px),
        Orientation::Vertical => (s.clock_comb_down_px, s.group_column_px),
    };
    arrange::Sizes {
        toolbar: s.toolbar_px,
        readout: s.readout_px,
        overview: s.overview_px,
        ruler: [
            style(RulerStyle::Instrument),
            style(RulerStyle::Vernier),
            style(RulerStyle::Compact),
        ],
        marker_lane: s.marker_lane_px.1,
        marker_column: s.marker_column_px,
        header: [s.header_px, s.header_narrow_px.1, s.header_narrow_px.0],
        group_row: s.lane_small_px,
        group_tier: s.head_group_tier_px,
        track_tier: s.head_track_tier_px,
        group_column: column,
        clock_comb: comb,
    }
}

/// Paints the window at `origin` and takes this frame's input: the wheel moves `scroll` across, the wheel sideways,
/// Shift+wheel and a drag move `view`'s time, a click on a lane puts the cursor there.
///
/// # Errors
///
/// A window the view refuses to pan or zoom to.
pub fn show(
    ui: &mut Ui,
    origin: Pos2,
    theme: &Theme,
    view: &mut ViewState,
    input: &WindowInput,
    content: &mut dyn LaneContent,
    scroll: &mut f32,
) -> Result<WindowResponse, WindowError> {
    let a = input.arrangement;
    let r = |x: Area| rect(origin, x);
    let painter = ui.painter().clone();
    painter.rect_filled(r(Area::new(0.0, 0.0, a.toolbar.x1, a.readout.y1)), 0.0, theme.colors.bg);
    let ruler_layout = lay_out_ruler(&painter, theme, view, input);
    chrome::lanes(&painter, origin, theme, input, content);
    chrome::markers(&painter, origin, theme, input, view);
    chrome::marks(&painter, origin, theme, a, &ruler_layout);
    let toggled = chrome::heads(ui, &painter, origin, theme, a, content);
    ruler::paint(&painter, r(a.ruler), theme, &ruler_layout);
    let mut style = ruler_layout.style;
    let picked_style = ruler::show_head(ui, &painter, r(a.ruler_head), theme, &ruler_layout, input.clock_name, &mut style).then_some(style);
    chrome::overview(&painter, origin, theme, input, view, content);
    let orientation = chrome::toolbar(ui, &painter, origin, theme, a, input.title);
    chrome::readout(&painter, origin, theme, view, input);
    chrome::hint(&painter, origin, theme, a);
    let hover = ui.input(|i| i.pointer.hover_pos()).and_then(|p| a.hit(p.x - origin.x, p.y - origin.y));
    let clicked = navigate(ui, origin, view, input, scroll)?.and_then(|p| a.hit(p.x - origin.x, p.y - origin.y));
    Ok(WindowResponse {
        ruler: ruler_layout,
        orientation,
        ruler_style: picked_style,
        toggled,
        hover,
        clicked,
    })
}

/// The ruler's layout over the lanes' length, in the window's style and orientation.
fn lay_out_ruler(painter: &Painter, theme: &Theme, view: &ViewState, input: &WindowInput) -> RulerLayout {
    let a = input.arrangement;
    let markers: Vec<(Tick, u32)> = input.markers.iter().map(|m| (m.tick, m.number)).collect();
    let ri = RulerInput {
        style: a.ruler_style,
        clock: view.clock(),
        cursor: view.cursor(),
        selection: view.selection().range(),
        markers: &markers,
        data: input.data,
        idle: input.idle,
        reference: view.offset_reference(),
        date: DateStyle::default(),
    };
    let width = ruler::tick_width(painter, theme);
    eventfull_view::ruler::layout(input.axis, &ri, &LabelFit::new(a.orientation, &width))
}

/// Points of a right-drag along time that zoom by a factor of e.
const DRAG_ZOOM_PX: f64 = 200.0;

/// The wheel, a drag along time and a click over the lanes, the ruler and the marker column; where a click on the lanes
/// was.
fn navigate(ui: &Ui, origin: Pos2, view: &mut ViewState, input: &WindowInput, scroll: &mut f32) -> Result<Option<Pos2>, WindowError> {
    let a = input.arrangement;
    let Some(vp) = Viewport::new(f64::from(a.along_len())) else {
        return Ok(None);
    };
    let r = |x: Area| rect(origin, x);
    let timed = r(a.body).union(r(a.ruler)).union(r(a.markers));
    let lanes = ui.interact(r(a.body), ui.id().with("eventfull-window-lanes"), Sense::click_and_drag());
    let along = |p: Pos2| f64::from(a.along_at(p.x - origin.x, p.y - origin.y));
    let mut clicked = None;
    if lanes.clicked()
        && let Some(p) = lanes.interact_pointer_pos()
    {
        let s = input.axis.seconds_at(along(p));
        let t = view.window().tick_at(view.clock(), s, Rounding::NearestEven)?;
        view.set_cursor(Some(t));
        clicked = Some(p);
    }
    if lanes.double_clicked()
        && let Some(run) = input.run
    {
        view.fit(run)?;
    }
    if lanes.dragged_by(PointerButton::Secondary)
        && let Some(p) = lanes.interact_pointer_pos()
    {
        // right-drag zooms about where it started: towards later time zooms in
        let d = lanes.drag_delta();
        let d = match a.orientation {
            Orientation::Horizontal => d.x,
            Orientation::Vertical => d.y,
        };
        let at = ui.input(|i| i.pointer.press_origin()).unwrap_or(p);
        if d != 0.0 {
            view.zoom_about_px(along(at), (f64::from(d) / DRAG_ZOOM_PX).exp(), vp)?;
        }
    }
    if lanes.dragged_by(PointerButton::Primary) {
        let d = lanes.drag_delta();
        let d = match a.orientation {
            Orientation::Horizontal => d.x,
            Orientation::Vertical => d.y,
        };
        if d != 0.0 {
            view.pan_px(-f64::from(d), vp)?;
        }
    }
    // the heads take the wheel too, for the lanes across; zoom needs a point along time
    let Some(p) = ui.input(|i| i.pointer.hover_pos()).filter(|p| timed.union(r(a.heads)).contains(*p)) else {
        return Ok(clicked);
    };
    let (delta, mods, zoom) = ui.input(|i| (i.smooth_scroll_delta, i.modifiers, i.zoom_delta()));
    if zoom != 1.0 && timed.contains(p) {
        view.zoom_about_px(along(p), f64::from(zoom), vp)?;
    }
    match arrange::wheel(Wheel { dx: delta.x, dy: delta.y, shift: mods.shift, zoom: mods.command }) {
        Some(WheelAction::Time(d)) => view.pan_px(f64::from(d), vp)?,
        Some(WheelAction::Across(d)) => *scroll = a.clamp_scroll(*scroll + d),
        None => {}
    }
    Ok(clicked)
}
