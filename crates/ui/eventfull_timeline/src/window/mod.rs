//! The window's chrome over an [Arrangement], with time running across or down.
//!
//! Overview strip with the window's name and orientation switch in its head cell, ruler, marker column (while a marker
//! exists), lane and group heads, cursor and selection across the lanes, the skimmer of another linked view's pointer
//! (IX-1), readout bar, the "+N lanes" chips and the scroll bar.
//!
//! The lanes themselves come from the host through [LaneContent]: an event, series or packet lane paints its head and
//! body into the rects the arrangement gives it, in the window's orientation. [show] paints and takes the input of one
//! frame: the switch, the ruler style, folding a group, the wheel, drags, a click for the cursor, the chips and the
//! scroll bar.
//!
//! The pointer, the same in both orientations but for the wheel, whose axes turn with the window: a wheel turned up or
//! down moves what it scrolls up or down on screen. The wheel's keys below are eventfull's preset; a host picks
//! another with [set_input_map](crate::input::set_input_map) (IX-23): DaVinci Resolve's scrolls time with Ctrl, zooms
//! with Alt and goes faster with Shift.
//!
//! | Input | Time across | Time down |
//! |---|---|---|
//! | Wheel | scrolls the lanes across | scrolls time |
//! | Wheel sideways | scrolls time | scrolls the lane columns across |
//! | Shift+wheel | scrolls time | same |
//! | Alt+wheel | the wheel's own scroll, five times as far | same |
//! | Alt+Shift+wheel | scrolls time five times as far | same |
//! | Ctrl+wheel, pinch | zooms time about the pointer | same |
//! | Click on a lane | puts the cursor there | same |
//! | Drag on the lanes | selects a range on the lanes it crosses ([LaneDrag::Select], the default) | same |
//! | Shift+drag on the lanes | moves the near end of the range, adding the lanes it crosses | same |
//! | Drag from inside the selection | moves it along time, its length kept | same |
//! | Drag from an end of the selected range | moves that end | same |
//! | Drag on the lanes with a shape tool ([WindowInput::tool]) | draws a rectangle, a lasso or a free stroke ([WindowResponse::drawn]) | same |
//! | Click, or a drag let go, on the lanes or the ruler while [TimePin::picking] | picks that time and moves nothing ([WindowResponse::time_picked]) | same |
//! | Ctrl+drag (Cmd on a Mac) on the lanes | drags the cursor (a scrub); selects with [LaneDrag::Scrub] | same |
//! | Drag on the ruler, or from the cursor's line | drags the cursor (a scrub) | same |
//! | Middle-drag | pans time | same |
//! | A drag along time held past an end of the lanes | pans time that way, faster the further past | same |
//! | Right-drag | zooms about where it started, towards later time in | same |
//! | Double-click on a lane | fits all the data | same |
//! | The "+N lanes" chips | scroll the lanes a page on, or back to the lanes scrolled past | same |
//! | Drag on the scroll bar | scrolls the lanes across | same |
//! | The width button, a width in its menu | zooms to that width about the cursor, else the middle | same |
//! | The follow button after the ruler styles | turns follow on or off, or takes the view back after a pan let go | same |
//! | Drag on follow's handle (the ruler's triangle) | moves the place follow holds the cursor at | same |
//! | Drag on the overview's window box | pans time | same |
//! | Drag on either end of the overview's box | moves that end of the window: a zoom about the other | same |
//! | Click on the overview beside its box | centres the window there | same |
//! | Double-click on the overview | fits the data's whole span | same |
//! | Right-click on the overview | the width button's menu | same |
//! | The heads switch, at the corner's start | steps the lanes' heads: full, names, icons (TL-314) | same |
//! | Drag on the header column's edge | sets its width; under the narrowest, a strip (TL-314) | - |
//! | The pointer on a strip's head or corner | opens it whole beside the strip (TL-314) | same |
//! | The gear after the orientation switch | opens the host's view settings (TL-156) | same |

pub mod bar;
mod chrome;
mod follow;
mod overview;
mod pin;
mod select;
mod strip;
pub mod sweep;
pub mod tools;
pub mod transport;
mod width;

pub(crate) use chrome::{MARKER_NAME_GAP_PX, SCROLL_GRAB_PX, clear_of_scroll_bar, group_shown, marker_box};
pub use follow::HANDLE_LABEL as FOLLOW_HANDLE_LABEL;
pub use overview::OVERVIEW_LABEL;
pub use pin::TimePin;
pub(crate) use select::Ground;
pub use select::{LaneDrag, Outline};
pub(crate) use strip::{HEADS_KEY, lift};
pub use strip::{HEADS_LABEL, HeadsAsk, RaisedShown};
pub use width::{FIT_ALL_LABEL, WIDTH_LABEL, WidthPick, open_menu as open_width_menu};

use std::time::Duration;

use eventfull_core::TrackId;
use eventfull_store::{LaneTrack, Tracks};

use egui::{Painter, PointerButton, Pos2, Rect, Sense, Ui, pos2};
use eventfull_time::{Clock, ClockKey, FloatSecs, Moment, Tick, TickSpan};
use eventfull_view::arrange::{self, Area, Arrangement, Hit, RaisedOf, ReadoutField, Slot, SlotKind, Wheel, WheelAction};
use eventfull_view::ruler::{DateStyle, LabelFit, Pointed, RulerInput, RulerLayout, RulerMoments, RulerStyle};
use eventfull_view::shape::{SelectTool, Shape};
use eventfull_view::{GroupKeyOwned, Orientation, Spans, TimeAxis, ViewState, Viewport, WindowError};

use crate::head::HeadState;
use crate::input::{self, WheelTurn};
use crate::ruler::{self, RulerPick};
use crate::theme::Theme;

/// What fills the lanes: the host's lane painters.
pub trait LaneContent {
    /// Paints the head cell of `slot`, a track's lane or a clock lane group's comb.
    fn head(&mut self, painter: &Painter, slot: &Slot, rect: Rect, o: Orientation);
    /// Paints the head cell of `slot` with `painter`, cut to the heads, and adds its widgets to `ui` (TL-215): a
    /// content whose heads hold widgets lays them out here. [Self::head] by default.
    fn head_ui(&mut self, ui: &mut Ui, painter: &Painter, slot: &Slot, rect: Rect, o: Orientation) {
        let _ = ui;
        self.head(painter, slot, rect, o);
    }
    /// Paints the full head of `slot` opened beside a strip (TL-314) and adds its widgets to `ui`, as [Self::head_ui]
    /// does for a head that shows whole; its buttons show, wherever the pointer is.
    fn raised_head(&mut self, ui: &mut Ui, painter: &Painter, slot: &Slot, rect: Rect, o: Orientation) {
        self.head_ui(ui, painter, slot, rect, o);
    }
    /// The most pressing state of the lanes in the folded group of `slot`, for the light its head shows at `light`
    /// (TL-313); none, no light: by default.
    fn folded_state(&mut self, slot: &Slot, light: Rect) -> Option<HeadState> {
        let _ = (slot, light);
        None
    }
    /// Paints over the background of `slot`, its fill and separator down already and no body yet: what the lane's body
    /// and every pass that draws bodies at once sit on (TL-311). Nothing by default.
    fn background(&mut self, painter: &Painter, slot: &Slot, rect: Rect, o: Orientation) {
        let _ = (painter, slot, rect, o);
    }
    /// Called once a frame after every lane's background and before the first [Self::body], with the lanes' clip:
    /// where a pass that draws every body at once puts its shape. Nothing by default.
    fn bodies(&mut self, painter: &Painter) {
        let _ = painter;
    }
    /// Paints the body of `slot` along `axis`: a track's lane, a group's summary, or a clock's comb.
    fn body(&mut self, painter: &Painter, slot: &Slot, rect: Rect, o: Orientation, axis: &TimeAxis);
    /// Paints the body of the view lane in `slot` into `ui` at `rect`, cut to `clip`, along `axis`, after every other
    /// body; its widgets take the pointer over the window's own (TL-202). Nothing by default.
    fn view_body(&mut self, ui: &mut Ui, view: &mut ViewState, (slot, rect, clip): (&Slot, Rect, Rect), axis: &TimeAxis) {
        let _ = (ui, view, slot, rect, clip, axis);
    }
    /// The clock `key` of a lane group and the group's own axis, as long as `main`, for the pointer's time on the ruler
    /// (TL-350); none by default.
    fn clock_axis(&self, key: ClockKey, main: &TimeAxis) -> Option<(&Clock, TimeAxis)> {
        let _ = (key, main);
        None
    }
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
    /// The project's name or source, such as a URL: the overview's head cell shows it, "eventfull" where it is empty.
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
    /// The data's whole span: what Fit all and a double-click on the lanes fit; none turns them off.
    pub fits: Option<TickSpan>,
    /// The readout bar's fields after the view's own ("in view", "selected").
    pub readout: &'a [ReadoutField],
    /// What a plain primary drag on the lanes does; none while something else takes it, such as a drawing tool.
    pub lane_drag: Option<LaneDrag>,
    /// What a selecting drag draws: the time range, or a shape the window hands back in [WindowResponse::drawn] for
    /// the host to select by (TL-207).
    pub tool: SelectTool,
    /// Whether the readout bar has the tool buttons; a host that draws its own set leaves them out (TL-365).
    pub tool_buttons: bool,
    /// The ghost pin, and whether the next click picks a time (TL-365).
    pub pin: TimePin,
    /// The selected shape's outlines on screen, which a drag moves the shape by (TL-295); empty without one.
    pub outlines: &'a [Outline],
    /// Whether the brand cell shows the settings gear beside the orientation switch; its click comes back in
    /// [WindowResponse::settings] for the host's popover (TL-156).
    pub settings: bool,
    /// The pinned slots, as indices into [Arrangement::slots], that are time's strips, such as a lane of pictures: over
    /// them, as over the ruler, the plain wheel zooms time (IX-26). Over every other lane, pinned or not, it scrolls
    /// the lanes (TRK-20).
    pub strips: &'a [usize],
    /// The transport's part at the readout bar's left; none leaves it out (TL-237).
    pub transport: Option<&'a transport::TransportBar>,
    /// The tracks of the lanes: a graph of the numbers in a track's items selects that track (TRK-9). None where every lane
    /// draws its own.
    pub tracks: Option<&'a Tracks>,
}

impl WindowInput<'_> {
    /// The track whose items lane `lane` shows, which a selection over the lane is of.
    pub(crate) fn track_of(&self, lane: LaneTrack) -> TrackId {
        self.tracks.map_or(lane, |t| t.track_of(lane)).track
    }
}

/// What one frame of a window did.
#[derive(Debug, Clone)]
pub struct WindowResponse {
    /// The ruler as laid out this frame.
    pub ruler: RulerLayout,
    /// The orientation switch in the overview's head cell picked this orientation (S1).
    pub orientation: Option<Orientation>,
    /// The ruler's head picked this style (S2).
    pub ruler_style: Option<RulerStyle>,
    /// A group head was clicked: fold or unfold it.
    pub toggled: Option<GroupKeyOwned>,
    /// What the pointer is over.
    pub hover: Option<Hit>,
    /// What a click on the lanes hit this frame; the cursor moved there too.
    pub clicked: Option<Hit>,
    /// The time a click on the lanes or the ruler picked this frame, while [TimePin::picking]; it moved nothing
    /// (TL-365).
    pub time_picked: Option<Tick>,
    /// The exact place of [Self::time_picked] (TL-396).
    pub time_picked_moment: Option<Moment>,
    /// Where the ghost pin was drawn this frame, in points along time from the lanes' start (TL-365); none without
    /// one or while its time is not on screen.
    pub ghost: Option<f64>,
    /// A drag on the lanes, the ruler or the cursor's line, or a click on the ruler, moved the cursor this frame.
    pub scrubbed: bool,
    /// The place under the pointer itself as a click or a drag put the cursor this frame, moved or not (TL-396): the
    /// cursor went to the tick nearest it, a snap goes from here.
    pub pointed: Option<Moment>,
    /// A drag on the lanes changed the view's selection this frame (IX-2).
    pub selected: bool,
    /// The shape a drag with a shape tool drew, or a drag moved, when it changed this frame, in fractions of the lanes on screen: the
    /// host turns it into a selection ([Selection::shaped](eventfull_view::Selection::shaped)) by what it covers
    /// (TL-207).
    pub drawn: Option<Shape>,
    /// What the readout bar's tools and chip asked: a tool picked, the chip's clear button, its menu (TL-207); the
    /// transport's buttons (TL-237); nothing while the window has no bar (TL-233). A width its menu picked is applied
    /// already; a transport ask is the host's to do.
    pub tools: bar::BarAsk,
    /// The settings gear, where [WindowInput::settings] asked for it and the brand cell had room: a host opens its
    /// popover under it (TL-156).
    pub settings: Option<egui::Response>,
    /// Where the hover line was drawn this frame, in points along time from the lanes' start (TL-188); none while the
    /// pointer is not over the lanes, the marker column or the ruler.
    pub hover_line: Option<f32>,
    /// Where on screen a click on the ruler opens a fold or skips an idle stretch, laid out this frame (TL-50).
    pub picks: Vec<(Rect, RulerPick)>,
    /// What the corner's switch or the header column's edge asked of the lanes' heads (TL-314).
    pub heads: Option<HeadsAsk>,
    /// The full head or corner open beside a strip, painted last: a host that paints over the lanes after this call
    /// moves it on top again (TL-314).
    pub raised: Option<RaisedShown>,
    /// The sweep's parts the lanes were painted in, and where the lanes' shapes were copied to (TL-197); none while
    /// the window is drawn as it is.
    pub sweep: Option<(sweep::Swept, sweep::Copied)>,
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
        head_names: s.head_names_px,
        head_icons: s.head_icons_px,
        head_row: s.head_row_px,
    }
}

/// Paints the window at `origin` and takes this frame's input.
///
/// The input is the table in the module's docs: the wheel across the lanes, the chips and the scroll bar move `scroll`
/// across; the wheel along time and a middle-drag move `view`'s time; a click or a drag puts its cursor.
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
    painter.rect_filled(r(Area::new(0.0, 0.0, a.readout.x1, a.readout.y1)), 0.0, theme.colors.bg);
    let marked = logweaver_marks::span!(Level::Debug, "timeline.ruler.layout");
    let mut ruler_layout = lay_out_ruler(&painter, theme, view, input);
    drop(marked);
    // a sweep paints along time as a plain window, then moves it into its parts (TL-197)
    let swept = a
        .sweep
        .map(|s| sweep::Swept::new(origin, a, &s, painter.pixels_per_point(), input.axis.pan_anchor()));
    let along_time = |paint: &mut dyn FnMut()| {
        if let Some(s) = &swept {
            Some(s.paint(&painter, paint).1)
        } else {
            paint();
            None
        }
    };
    let mut hover_line = None;
    let ghost = input.pin.along(view, input);
    // the window's own responses before the lanes paint: a view lane's widgets, made after, take the pointer over them
    let over = Over::new(ui, origin, a);
    let copied = along_time(&mut || {
        let marked = logweaver_marks::span!(Level::Debug, "timeline.paint.lanes");
        chrome::lanes(ui, (&painter, origin, theme), (input, view), content);
        drop(marked);
        let _marked = logweaver_marks::span!(Level::Debug, "timeline.paint.marks");
        chrome::markers(&painter, origin, theme, input, view);
        chrome::marks(&painter, origin, theme, (input, view.selection()), &ruler_layout);
        chrome::skim(&painter, origin, theme, input, view);
        if let Some(along) = ghost {
            chrome::dashed(&painter, (origin, a), along, theme.colors.accent, theme);
        }
        hover_line = hover_pos(ui).and_then(|p| chrome::hover_line(&painter, origin, theme, a, p));
    });
    if let Some((along, at)) = hover_line.zip(hover_pos(ui)) {
        let second = clock_under(&*content, input, a.hit(at.x - origin.x, at.y - origin.y));
        point_ruler(&painter, theme, (view, input), (along, second), &mut ruler_layout);
    }
    let marked = logweaver_marks::span!(Level::Debug, "timeline.paint.heads");
    let toggled = chrome::heads(ui, (&painter, origin, theme), a, content);
    drop(marked);
    along_time(&mut || {
        let _marked = logweaver_marks::span!(Level::Debug, "timeline.paint.ruler");
        ruler::paint(&painter, r(a.ruler), theme, &ruler_layout);
        if let Some(along) = ghost {
            ruler::paint_ghost(&painter, r(a.ruler), theme, &ruler_layout, along);
        }
    });
    let cells = a.corner_cells();
    let mut corner = if a.is_strip() {
        strip::blank(&painter, (origin, theme), &cells);
        strip::CornerAsk::default()
    } else {
        strip::corner(ui, (&painter, origin, theme), &cells, (input, &ruler_layout), view)?
    };
    let stepped = strip::switch(ui, &painter, (origin, theme), a);
    let marked = logweaver_marks::span!(Level::Debug, "timeline.paint.overview");
    chrome::overview(&painter, origin, theme, input, view, content);
    overview::pointer(ui, (origin, theme), view, input)?;
    chrome::overview_head(&painter, (origin, theme), a);
    drop(marked);
    let hover = hover_pos(ui).and_then(|p| a.hit(p.x - origin.x, p.y - origin.y));
    let picks = ruler::picks(&painter, r(a.ruler), theme, &ruler_layout);
    let picks = match &swept {
        Some(s) => s.picks(picks),
        None => picks,
    };
    let nav = navigate(ui, (origin, &over), view, (input, &picks), scroll)?;
    // over the lanes' own response, so the chips and the bar take the pointer
    chrome::overflow(ui, &painter, origin, theme, a, scroll);
    // a host that places the bar's parts in its own bar gives it no room (TL-233)
    let tools = if a.readout.y1 > a.readout.y0 {
        let mut parts = bar::BarParts::of(view, input.readout, input.tool)
            .with_all(input.fits)
            .with_transport(input.transport.cloned());
        if !input.tool_buttons {
            parts = parts.without_tool_buttons();
        }
        bar::show(ui, &painter, theme, (r(a.readout), &parts), (view, input.fits))?
    } else {
        bar::BarAsk::default()
    };
    follow::handle(ui, &painter, (origin, theme), a, view)?;
    let dragged = strip::edge(ui, &painter, (origin, theme), a);
    // last, over the lanes and before what else took the pointer there
    let mut raised = None;
    if let Some(at) = a.raised {
        let start = strip::next_shape(&painter);
        let (ground, response) = strip::ground(ui, &painter, (origin, theme), &at);
        match at.of {
            RaisedOf::Corner => {
                let by = (at.place.x0 - a.corner.area().x0, at.place.y0 - a.corner.area().y0);
                corner = strip::corner(ui, (&ground, origin, theme), &a.corner.moved(by.0, by.1), (input, &ruler_layout), view)?;
            }
            RaisedOf::Head(i) => {
                if let Some(slot) = a.slots.get(i) {
                    content.raised_head(ui, &ground, slot, r(at.place), a.orientation);
                }
            }
        }
        strip::border(&painter, (origin, theme), &at);
        raised = Some(RaisedShown { response, shapes: start..strip::next_shape(&painter) });
    }
    let clicked = nav.clicked.and_then(|p| a.hit(p.x - origin.x, p.y - origin.y));
    Ok(WindowResponse {
        ruler: ruler_layout,
        orientation: corner.orientation,
        ruler_style: corner.style,
        toggled,
        hover,
        clicked,
        time_picked: nav.time_picked.map(Moment::floor),
        time_picked_moment: nav.time_picked,
        ghost,
        scrubbed: nav.scrubbed,
        pointed: nav.pointed,
        selected: nav.selected,
        drawn: nav.drawn,
        tools,
        settings: corner.settings,
        heads: dragged.or(stepped),
        raised,
        hover_line,
        picks,
        sweep: swept.zip(copied),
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
        played_from: view.played_from(),
        looping: view.loop_span().is_some(),
        date: DateStyle::default(),
        wall_zero: view.wall_zero(),
        extent: view.held_extent(),
    };
    let at = RulerMoments {
        cursor: view.cursor_moment(),
        selection: view.selection().range_moments(),
        played_from: view.played_from_moment(),
    };
    let width = ruler::tick_width(painter, theme);
    eventfull_view::ruler::layout_at(input.axis, (&ri, &at), &LabelFit::new(a.orientation, &width))
}

/// The clock and the axis of the lane group under the pointer, where it runs on a clock of its own (TL-350).
fn clock_under<'c>(content: &'c dyn LaneContent, input: &WindowInput, hit: Option<Hit>) -> Option<(&'c Clock, TimeAxis)> {
    let Some(Hit::Lane { slot, .. }) = hit else { return None };
    let slots = &input.arrangement.slots;
    let group = slots.get(slot)?.lane_group;
    let key = slots.iter().find_map(|s| match s.kind {
        SlotKind::Clock(key) if s.lane_group == group => Some(key),
        _ => None,
    })?;
    content.clock_axis(key, input.axis)
}

/// Puts the pointer's time, `along` the axis, on `ruler`, with that of the `second` clock under it (TL-350).
fn point_ruler(
    painter: &Painter,
    theme: &Theme,
    (view, input): (&ViewState, &WindowInput),
    (along, second): (f32, Option<(&Clock, TimeAxis)>),
    ruler: &mut RulerLayout,
) {
    let width = ruler::tick_width(painter, theme);
    let pointed = Pointed {
        along: f64::from(along),
        clock: view.clock(),
        cursor: view.cursor_moment(),
        skim: view.free_moment(input.axis.offset_at(f64::from(along)), FloatSecs::of(input.axis.s_per_px())).ok(),
        date: DateStyle::default(),
        wall_zero: view.wall_zero(),
        second: second.as_ref().map(|(clock, axis)| (*clock, axis)),
    };
    ruler.point_at(input.axis, &pointed, &LabelFit::new(input.arrangement.orientation, &width));
}

/// Points of a right-drag along time that zoom by a factor of e.
const DRAG_ZOOM_PX: f64 = 200.0;
/// Points either side of the cursor's line that grab it.
const CURSOR_GRAB_PX: f32 = 4.0;

/// How fast a drag held past an end of an area moves what it drags along: points a second for each point past it.
const PAST_EDGE_PER_S: f32 = 8.0;
/// The slowest it moves, in points a second, so a pointer just past the end still moves it.
const PAST_EDGE_MIN_PX_PER_S: f32 = 120.0;
/// The longest frame it counts, so a stalled frame does not jump.
const PAST_EDGE_DT_MAX: Duration = Duration::from_millis(100);

/// Points to move this frame while a drag holds the pointer at `at`, past an end of `range`: faster the further past;
/// none while the pointer is inside it. Asks for the next frame, which moves on. The lanes scroll this way while a
/// lane's edge is dragged past them (TL-135), and the view pans while a drag along time is (TL-159).
pub(crate) fn past_edge_px(ui: &Ui, at: f32, range: egui::Rangef) -> Option<f32> {
    let past = if at < range.min {
        at - range.min
    } else if at > range.max {
        at - range.max
    } else {
        return None;
    };
    let dt = ui.input(|i| i.stable_dt).min(PAST_EDGE_DT_MAX.as_secs_f32());
    ui.ctx().request_repaint();
    Some(past.signum() * (past.abs() * PAST_EDGE_PER_S).max(PAST_EDGE_MIN_PX_PER_S) * dt)
}

/// Pans the view while a drag along time holds the pointer past either end of the lanes of `a` drawn at `origin`:
/// towards later time past the far end, earlier past the near one, faster the further past (TL-159). The drag puts
/// what it moves at the lanes' end, which shows later or earlier time each frame. Whether it panned: a window the view
/// can't pan to stays where it was.
pub(crate) fn edge_pan(ui: &Ui, origin: Pos2, view: &mut ViewState, a: &Arrangement) -> bool {
    let Some(vp) = Viewport::new(f64::from(a.along_len())) else {
        return false;
    };
    let Some(p) = ui.input(|i| i.pointer.latest_pos()) else {
        return false;
    };
    let body = rect(origin, a.body);
    let (at, range) = match a.orientation {
        Orientation::Horizontal => (p.x, body.x_range()),
        Orientation::Vertical => (p.y, body.y_range()),
    };
    past_edge_px(ui, at, range).is_some_and(|by| view.pan_px(f64::from(by), vp).is_ok())
}

/// What a frame's pointer did over the lanes, the ruler and the marker column.
#[derive(Default)]
struct Nav {
    /// Where a click on the lanes was.
    clicked: Option<Pos2>,
    /// The time a click picked.
    time_picked: Option<Moment>,
    /// The cursor was dragged.
    scrubbed: bool,
    /// The place under the pointer that put the cursor.
    pointed: Option<Moment>,
    /// A drag on the lanes changed the selection.
    selected: bool,
    /// A shape drag's shape, when it moved.
    drawn: Option<Shape>,
}

/// The window's own responses over the lanes (the pinned area's included), the ruler and the marker column.
struct Over {
    lanes: egui::Response,
    ruler: egui::Response,
    marks: egui::Response,
}

impl Over {
    /// The responses over the parts of `a` drawn at `origin`.
    fn new(ui: &Ui, origin: Pos2, a: &Arrangement) -> Self {
        let r = |x: Area| rect(origin, x);
        Self {
            lanes: ui.interact(r(a.lanes_area()), ui.scope_id().with("eventfull-window-lanes"), Sense::click_and_drag()),
            ruler: ui.interact(r(a.ruler), ui.scope_id().with("eventfull-window-ruler"), Sense::click_and_drag()),
            marks: ui.interact(r(a.markers), ui.scope_id().with("eventfull-window-markers"), Sense::drag()),
        }
    }
}

/// The wheel, drags and clicks over the lanes, the ruler and the marker column.
fn navigate(
    ui: &Ui,
    (origin, over): (Pos2, &Over),
    view: &mut ViewState,
    (input, picks): (&WindowInput, &[(Rect, RulerPick)]),
    scroll: &mut f32,
) -> Result<Nav, WindowError> {
    let a = input.arrangement;
    let Some(vp) = Viewport::new(f64::from(a.along_len())) else {
        return Ok(Nav::default());
    };
    let r = |x: Area| rect(origin, x);
    let timed = r(a.lanes_area()).union(r(a.ruler)).union(r(a.markers));
    let Over { lanes, ruler, marks } = over;
    for resp in [lanes, ruler] {
        let d = along_of(a.orientation, resp.drag_delta());
        if resp.dragged_by(PointerButton::Middle) && d != 0.0 {
            view.pan_px(-f64::from(d), vp)?;
        }
    }
    zoom_drag(ui, origin, view, (input, vp), lanes)?;
    if input.pin.picking {
        // the pointer picks a time: it neither selects nor moves the cursor
        let time_picked = pin::picked(ui, origin, view, input, [lanes, ruler])?;
        wheel(ui, (origin, timed), view, input, scroll)?;
        return Ok(Nav { time_picked, ..Nav::default() });
    }
    let click = lane_clicks(origin, view, input, lanes)?;
    let does = select::does(ui, origin, view, input, lanes);
    let (selected, drawn) = match does {
        d @ (select::Does::Move | select::Does::MoveStart | select::Does::MoveEnd) => {
            select::move_drag(ui, origin, view, input, (lanes, d))?
        }
        select::Does::Select => (select::drag(ui, origin, view, input, lanes)?, None),
        select::Does::Draw(kind) => (false, select::shape_drag(ui, origin, view, input, (lanes, kind))?),
        _ => (false, None),
    };
    let picked = ruler_pick(ui, view, ruler, picks)?;
    let scrubs = (does == select::Does::Scrub, !picked);
    let drag = drag_cursor(ui, (origin, timed), view, input, ([lanes, ruler, marks], scrubs))?;
    // a drag along time past the lanes' ends pans the view; the next frame's drag goes on from there
    let along_time = does != select::Does::Nothing || ruler.dragged_by(PointerButton::Primary) || marks.dragged_by(PointerButton::Primary);
    if along_time {
        edge_pan(ui, origin, view, a);
    }
    wheel(ui, (origin, timed), view, input, scroll)?;
    Ok(Nav {
        clicked: click.map(|(p, _)| p),
        time_picked: None,
        scrubbed: drag.is_some_and(|(_, moved)| moved),
        pointed: drag.map(|(at, _)| at).or(click.map(|(_, at)| at)),
        selected,
        drawn,
    })
}

/// A click on the ruler over a fold's band opens its idle stretch; over a skip pill, it moves the view past the
/// stretch by its length (TL-50). The pointer shows a hand over either. Whether a click picked one.
fn ruler_pick(ui: &Ui, view: &mut ViewState, ruler: &egui::Response, picks: &[(Rect, RulerPick)]) -> Result<bool, WindowError> {
    // a pill lies over a band: the last laid out is on top
    let pick_at = |p: Pos2| picks.iter().rev().find(|(r, _)| r.contains(p)).map(|(_, k)| *k);
    if ruler.hovered() && ruler.hover_pos().and_then(pick_at).is_some() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let Some(pick) = ruler.clicked().then(|| ruler.interact_pointer_pos()).flatten().and_then(pick_at) else {
        return Ok(false);
    };
    match pick {
        RulerPick::Open(span) => view.open_fold(span),
        RulerPick::Skip(span) => {
            let (w, clock) = (view.window(), view.clock());
            let d = w.offset_of(clock, span.end())? - w.offset_of(clock, span.start())?;
            view.pan(d)?;
        }
    }
    Ok(true)
}

/// A click on the lanes puts the cursor, a double-click fits all the data; where a click was, on screen and
/// in time.
fn lane_clicks(
    origin: Pos2,
    view: &mut ViewState,
    input: &WindowInput,
    lanes: &egui::Response,
) -> Result<Option<(Pos2, Moment)>, WindowError> {
    let mut clicked = None;
    if lanes.clicked()
        && let Some(p) = lanes.interact_pointer_pos()
    {
        let m = select::moment_at(origin, view, input, p)?;
        view.set_cursor_moment(Some(m));
        clicked = Some((p, select::under(origin, view, input, p)?));
    }
    if lanes.double_clicked()
        && let Some(all) = input.fits
    {
        view.fit(all)?;
    }
    Ok(clicked)
}

/// A right-drag on the lanes zooms about where it started: towards later time zooms in.
fn zoom_drag(
    ui: &Ui,
    origin: Pos2,
    view: &mut ViewState,
    (input, vp): (&WindowInput, Viewport),
    lanes: &egui::Response,
) -> Result<(), WindowError> {
    let a = input.arrangement;
    if lanes.dragged_by(PointerButton::Secondary)
        && let Some(p) = lanes.interact_pointer_pos()
    {
        let d = along_of(a.orientation, lanes.drag_delta());
        let at = ui.input(|i| i.pointer.press_origin()).unwrap_or(p);
        if d != 0.0 {
            view.zoom_about_px(f64::from(a.along_at(at.x - origin.x, at.y - origin.y)), (f64::from(d) / DRAG_ZOOM_PX).exp(), vp)?;
        }
    }
    Ok(())
}

/// Where the pointer is while it is over `ui`'s layer: None while a window, popup or other area above that layer
/// covers it, which takes the pointer there.
pub(crate) fn hover_pos(ui: &Ui) -> Option<Pos2> {
    let p = ui.input(|i| i.pointer.hover_pos())?;
    ui.ctx().layer_id_at(p).is_none_or(|l| l == ui.layer_id()).then_some(p)
}

/// The wheel and pinch over the lanes, the ruler, the marker column (`timed`) and the heads: the lanes across and time,
/// both at once for a touchpad moved diagonally (IX-25), or a zoom about the pointer, with the keys of the host's
/// [input map](crate::input) (IX-23). Over the ruler and the pinned strips ([WindowInput::strips]), time's strips, the
/// map's strip keys say (IX-26).
fn wheel(ui: &Ui, (origin, timed): (Pos2, Rect), view: &mut ViewState, input: &WindowInput, scroll: &mut f32) -> Result<(), WindowError> {
    let a = input.arrangement;
    let Some(vp) = Viewport::new(f64::from(a.along_len())) else {
        return Ok(());
    };
    // the heads take the wheel too, for the lanes across; zoom needs a point along time. A wheel over something drawn
    // above the window, a popup or a fullscreen viewer, is that one's.
    let over = timed.union(rect(origin, a.heads));
    let Some(p) = hover_pos(ui).filter(|p| over.contains(*p) && ui.rect_contains_pointer(over)) else {
        return Ok(());
    };
    let turn_id = ui.scope_id().with("eventfull-window-wheel-turn");
    if over_strip(a, input.strips, p - origin) {
        // no lanes to scroll across there: the plain wheel zooms (IX-26)
        let at = f64::from(a.along_at(p.x - origin.x, p.y - origin.y));
        return input::move_by_strip(view, input::strip_turn(ui, turn_id), at, vp);
    }
    let keys = input::input_map(ui.ctx()).wheel;
    let turn = WheelTurn::read(ui, turn_id);
    let zooms = input::holds(turn.modifiers, keys.zoom());
    let zoom = if zooms { turn.zoom() } else { f64::from(turn.pinch) };
    if zoom != 1.0 && timed.contains(p) {
        view.zoom_about_px(f64::from(a.along_at(p.x - origin.x, p.y - origin.y)), zoom, vp)?;
    }
    let WheelAction { time, across } = arrange::wheel(Wheel {
        dx: turn.delta.x,
        dy: turn.delta.y,
        along: input::holds(turn.modifiers, keys.along()),
        fast: input::holds(turn.modifiers, keys.fast()),
        zoom: zooms,
        orientation: a.orientation,
    });
    if time != 0.0 {
        view.pan_px(f64::from(time), vp)?;
    }
    if across != 0.0 {
        *scroll = a.clamp_scroll(*scroll + across);
    }
    Ok(())
}

/// Whether `at`, from the window's origin, is over one of time's strips: the ruler, or the body of a pinned slot that
/// `strips` names. The rest of the pinned area holds lanes like any other (TRK-20).
fn over_strip(a: &Arrangement, strips: &[usize], at: egui::Vec2) -> bool {
    match a.hit(at.x, at.y) {
        Some(Hit::Ruler(_)) => true,
        Some(Hit::Lane { slot, .. }) => strips.contains(&slot) && a.slots.get(slot).is_some_and(|s| s.pinned),
        _ => false,
    }
}

/// Drags the cursor (a scrub); the place the drag holds it at and whether it moved, None without a drag.
///
/// A primary drag on the lanes (when `lanes_scrub`), the ruler or the marker column (`over`, in that order), or a click
/// on the ruler that picked nothing else (`ruler_scrub`), puts the cursor under the pointer; a drag from the cursor's line keeps its distance. The resize pointer
/// shows over the line and while dragging.
fn drag_cursor(
    ui: &Ui,
    (origin, timed): (Pos2, Rect),
    view: &mut ViewState,
    input: &WindowInput,
    (over, (lanes_scrub, ruler_scrub)): ([&egui::Response; 3], (bool, bool)),
) -> Result<Option<(Moment, bool)>, WindowError> {
    let a = input.arrangement;
    let len = f64::from(a.along_len());
    let along = |p: Pos2| f64::from(a.along_at(p.x - origin.x, p.y - origin.y));
    let cursor = along_cursor(view, input);
    let near_line = |p: Pos2| cursor.is_some_and(|c| (c - along(p)).abs() <= f64::from(CURSOR_GRAB_PX));
    let [_, ruler, _] = over;
    let ruler_click = (ruler_scrub && ruler.clicked()).then(|| ruler.interact_pointer_pos()).flatten();
    let scrubs = over.into_iter().enumerate().filter(|(i, _)| *i > 0 || lanes_scrub).map(|(_, x)| x);
    let at = match scrubs.into_iter().find(|x| x.dragged_by(PointerButton::Primary)) {
        Some(x) => x.interact_pointer_pos().map(|p| along(p) + grab_offset(ui, x, cursor, near_line, along)),
        None => ruler_click.map(along),
    };
    let over_line = hover_pos(ui).is_some_and(|p| timed.contains(p) && near_line(p));
    if at.is_some() || (over_line && !ui.input(|i| i.pointer.any_down())) {
        ui.ctx().set_cursor_icon(match a.orientation {
            Orientation::Horizontal => egui::CursorIcon::ResizeHorizontal,
            Orientation::Vertical => egui::CursorIcon::ResizeVertical,
        });
    }
    let Some(at) = at else { return Ok(None) };
    let s = input.axis.offset_at(at.clamp(0.0, len));
    let m = view.free_moment(s, FloatSecs::of(input.axis.s_per_px()))?;
    let at = view.moment_at(s)?;
    if view.cursor_moment() == Some(m) {
        return Ok(Some((at, false)));
    }
    view.scrub_moment(m);
    Ok(Some((at, true)))
}

/// The component of `v` along time.
fn along_of(o: Orientation, v: egui::Vec2) -> f32 {
    match o {
        Orientation::Horizontal => v.x,
        Orientation::Vertical => v.y,
    }
}

/// Points along the lanes of the view's cursor, when it lies on the axis.
fn along_cursor(view: &ViewState, input: &WindowInput) -> Option<f64> {
    view.cursor_moment()
        .and_then(|m| input.axis.offset_of_moment(view.clock(), m))
        .and_then(|s| input.axis.along_at(s))
}

/// How far the cursor stays from the pointer for the drag `resp`.
///
/// A drag that began on the cursor's line keeps the distance it began at, so the line does not jump; any other puts the
/// cursor under the pointer.
fn grab_offset(ui: &Ui, resp: &egui::Response, cursor: Option<f64>, near_line: impl Fn(Pos2) -> bool, along: impl Fn(Pos2) -> f64) -> f64 {
    let key = ui.scope_id().with("eventfull-window-grab");
    if resp.drag_started() {
        let offset = ui
            .input(|i| i.pointer.press_origin())
            .filter(|p| near_line(*p))
            .zip(cursor)
            .map_or(0.0, |(p, c)| c - along(p));
        ui.data_mut(|d| d.insert_temp(key, offset));
    }
    ui.data(|d| d.get_temp::<f64>(key)).unwrap_or(0.0)
}
