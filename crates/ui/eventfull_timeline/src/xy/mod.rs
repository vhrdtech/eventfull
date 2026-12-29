//! The XY view (TL-150): a path in the plane beside the timeline, over a background the host draws, linked to the
//! timeline through a [ViewContext].
//!
//! The path comes from two series, x and y, with an optional heading (`eventfull_view::xy`); other runs of the same
//! series draw dimmed as ghosts. The view and the timeline share the cursor, the skim and the selection both ways:
//!
//! | Input | Does |
//! |---|---|
//! | Pointer near the path | marks the sample under it and shares its time as the skim: the timeline draws a line there |
//! | Click on the path | puts the cursor at the nearest sample's time |
//! | Drag along the path | scrubs the cursor, keeping to the branch it came along where the path crosses itself |
//! | Drag off the path, middle-drag, right-drag | pans |
//! | Wheel, pinch | zooms about the pointer, five times as far a turn with the host's fast key (IX-23) |
//! | Double-click off the path, the Fit button | fits the paths in the view |
//!
//! From the context it draws the cursor as the pose there (a heading arrow, or a dot without one), each ghost where it
//! was at the same tick, the skim another view gives as a ring, and the selected range as its stretch of path. A frame
//! draws each path from [XyPath::trace]: its points grow with the path's length on screen, not with its samples. A path
//! of more than [POINTS_MAX] points, such as a film of thousands of pictures, is drawn on the GPU instead, every stroke
//! of it over several frames (TL-374), and the view says how far it is ([XyView::notes]). Without a GPU it is thinned to
//! that many points, which the view says too.
//!
//! The Phosphor button draws the current run's path as light on a CRT's phosphor instead (TL-329): bright where the
//! beam is slow or crosses itself, faint where it is fast, fading behind the cursor, or behind the path's end without
//! one, by the persistence beside it. The host's [BeamProvider] draws it; without one the button is disabled. The host
//! keeps the look with its layout ([XyResponse::look_changed]). Ghosts stay lines.
//!
//! The menus at the upper left choose the phosphor's tube and the grid under the path (TL-355). A tube has its own light and
//! lets it glow as long as the real one did; it brings its dark screen on the light theme too, since light needs a dark
//! ground, and the controls keep the app's theme. A host that draws its own background takes that screen's colours from
//! [XyView::screen_theme]. P7 is two lights, a blue flash that fades soon over a yellow-green one that stays, so its colour
//! ages. A constellation's grid is fitted to the path until its handle is dragged; a double-click fits it again.
//!
//! The screen under the path is a choice of its own (TL-361): the theme's ground, black, or a real tube's face with the beam
//! off. Inks and light move towards white or black until they are readable on it, so a pale face shows dark traces. Glass
//! darkens it towards rounded corners and spreads the beam's light faintly; the marks, the legend and the controls lie over
//! it. The Selection switch draws the selected stretch over the path or leaves it out; the selection itself is the context's.

use std::sync::Arc;
use std::time::Duration;

use web_time::Instant;

use egui::{Align2, Color32, Painter, PointerButton, Pos2, Rect, Response, Sense, Shape, Stroke, Ui, pos2, vec2};
use eventfull_time::{Clock, Tick};
use eventfull_view::xy::{
    Beam, Bounds, Decay, GridInput, GridLayout, Trace, TraceView, XyGrid, XyLook, XyPath, XyStyle, XyTransform, YAxis,
};
use eventfull_view::{Shared, ViewContext, ViewLink};

use crate::input;
use crate::phosphor::{BeamProvider, GlassFrame};
use crate::theme::Theme;

mod controls;
mod grid;
mod long;
mod screen;

pub use long::{LIT_SAMPLES_MAX, XyNote};

use long::{Drawing, Lit, Pace, Shown};
use screen::{is_dark, light_on};

/// How near the path the pointer marks, clicks or drags a sample, in points.
pub const REACH_PX: f32 = 8.0;
/// The least distance between the points a path is drawn with, in points.
pub const STEP_PX: f64 = 1.0;
/// The most points one path draws as egui's shapes; a longer one is drawn on the GPU, or at a coarser step without one.
pub const POINTS_MAX: usize = 16_384;
/// A trace at a kept step with fewer than this share of [POINTS_MAX] points starts again at [STEP_PX].
const COARSE_SHARE: usize = 4;
/// The distance of the controls and of the legend from the view's corners.
const PAD_PX: f32 = 6.0;
/// The pose's arrow: from its point to its tip, and half its base.
const ARROW_PX: (f32, f32) = (11.0, 5.0);
/// The radius of a pose without a heading, and of the skim's ring.
const DOT_PX: f32 = 4.0;
const RING_PX: f32 = 6.0;
/// The widths of a path, of a ghost and of the selected stretch.
const PATH_PX: f32 = 1.5;
const GHOST_PX: f32 = 1.0;
const SELECTION_PX: f32 = 3.0;
/// How far the legend stands above labels along the lower edge.
const LEGEND_LIFT_PX: f32 = 16.0;
/// The handle that scales a constellation's grid, and the room around it that takes the pointer.
const HANDLE_PX: f32 = 7.0;
const HANDLE_REACH_PX: f32 = 18.0;
/// Full glass: the radius of the corners, at most this share of the view's shorter side, and what the corners lose.
const CORNER_PX: f32 = 20.0;
const CORNER_SHARE: f32 = 0.1;
const CORNER_SHADE: f32 = 0.45;

/// The host's drawing under the paths: it paints the world through the frame's transform.
pub type Background<'a> = &'a mut dyn FnMut(&Painter, &XyFrame);

/// One run's path as the view draws it.
#[derive(Debug, Clone)]
pub struct XyLayer {
    /// The run's name, for the legend.
    pub name: String,
    /// The path.
    pub path: Arc<XyPath>,
}

/// Where a frame draws: the view's rect and its transform, for the host's background.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct XyFrame {
    /// The view on screen.
    pub rect: Rect,
    /// World to screen, from the view's centre.
    pub transform: XyTransform,
}

impl XyFrame {
    /// The screen point of world point `p`.
    pub fn to_screen(&self, p: [f64; 2]) -> Pos2 {
        let s = self.transform.to_screen(p);
        self.rect.center() + vec2(s[0] as f32, s[1] as f32)
    }

    /// The world point at screen point `p`.
    pub fn to_world(&self, p: Pos2) -> [f64; 2] {
        let d = p - self.rect.center();
        self.transform.to_world([f64::from(d.x), f64::from(d.y)])
    }

    /// The world the view shows.
    pub fn visible(&self) -> Bounds {
        self.transform.visible([f64::from(self.rect.width()), f64::from(self.rect.height())])
    }
}

/// What the paths of the last frame cost.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct XyCost {
    /// Points drawn, every path together.
    pub points: usize,
    /// The coarsest step a path drew at, in points.
    pub step_px: f64,
    /// The time the traces and their shapes took on the UI thread, before egui tessellates them.
    pub took: Duration,
    /// The traces drawn again whole: a frame whose view is as before traces only the samples its paths grew by.
    pub traced_whole: usize,
    /// The samples traced on from the kept traces, every path together.
    pub traced_on: usize,
    /// The segments handed to the GPU, for light and for long paths.
    pub lit: usize,
    /// The lights and long paths this frame left unfinished: the next goes on with them.
    pub unfinished: usize,
    /// The part done of the one with the most to do, 1 when all are whole.
    pub done: f32,
}

impl Default for XyCost {
    fn default() -> Self {
        Self {
            points: 0,
            step_px: 0.0,
            took: Duration::ZERO,
            traced_whole: 0,
            traced_on: 0,
            lit: 0,
            unfinished: 0,
            done: 1.0,
        }
    }
}

impl XyCost {
    /// Counts how a trace was made.
    fn made(&mut self, made: Made) {
        match made {
            Made::Kept => {}
            Made::On(n) => self.traced_on += n,
            Made::Whole => self.traced_whole += 1,
        }
    }
}

/// What one frame of the view did.
#[derive(Debug, Clone)]
pub struct XyResponse {
    /// The view's response.
    pub response: Response,
    /// The cursor the view put this frame, by a click or a drag on the path.
    pub cursor_moved: Option<Tick>,
    /// The sample of the current path under the pointer.
    pub hovered: Option<usize>,
    /// The look a person chose this frame, for the host to save
    /// ([LayoutOwned::set_xy_look](eventfull_view::LayoutOwned::set_xy_look)).
    pub look_changed: Option<XyLook>,
}

/// One layer's trace, kept between frames with the view, the step and the samples it was drawn for.
#[derive(Debug, Default)]
struct Traced {
    trace: Trace,
    step_px: f64,
    px_per_unit: f64,
    /// The view and the samples the trace holds; None once its path was replaced.
    drawn: Option<(XyTransform, [f64; 2], core::ops::Range<usize>)>,
    /// The samples have more points there than a trace may: it holds none of them.
    is_long: bool,
    /// Their line on the GPU instead.
    long: Option<Beam>,
}

/// How a layer's trace was made this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Made {
    /// Kept: the view and the samples are as before.
    Kept,
    /// Traced on over this many samples the path grew by.
    On(usize),
    /// Traced again whole.
    Whole,
}

impl Traced {
    /// Traces samples `range` of `path`; the step drawn at and how. None when they take more than [POINTS_MAX] points,
    /// unless `is_thinned`: then the step grows until they fit.
    ///
    /// In the view of the last frame, from the same first sample, the trace is kept, and a path grown since traces on
    /// over its new samples only ([XyPath::trace_on]). Otherwise it is drawn again whole: at the last frame's scale from
    /// the last frame's step, so a pan of a long path traces once, not once per step tried; a trace with fewer than a
    /// [COARSE_SHARE] of [POINTS_MAX] points there was coarser than it needs and starts again at [STEP_PX].
    fn trace(&mut self, path: &XyPath, view: &TraceView, range: core::ops::Range<usize>, is_thinned: bool) -> Option<(f64, Made)> {
        let fits_so = if is_thinned {
            !self.is_long
        } else {
            self.is_long || self.step_px <= STEP_PX
        };
        if let Some((transform, size, held)) = &mut self.drawn
            && *transform == view.transform
            && *size == view.size_px
            && held.start == range.start
            && held.end <= range.end
            && fits_so
        {
            if self.is_long {
                // a path only grows: it stays too long
                held.end = range.end;
                return None;
            }
            if held.end == range.end {
                return Some((self.step_px, Made::Kept));
            }
            let grown = range.end - held.end;
            if path.trace_on(&TraceView { step_px: self.step_px, ..*view }, held.end, range.clone(), &mut self.trace) {
                held.end = range.end;
                return Some((self.step_px, Made::On(grown)));
            }
        }
        let scale = view.transform.px_per_unit();
        self.drawn = Some((view.transform, view.size_px, range.clone()));
        self.is_long = false;
        if !is_thinned {
            (self.step_px, self.px_per_unit) = (STEP_PX, scale);
            if path.trace_fits(view, range, &mut self.trace) {
                return Some((STEP_PX, Made::Whole));
            }
            self.is_long = true;
            self.trace.clear();
            return None;
        }
        let hint = if scale == self.px_per_unit {
            self.step_px.max(STEP_PX)
        } else {
            STEP_PX
        };
        let mut step = path.trace(&TraceView { step_px: hint, ..*view }, range.clone(), &mut self.trace);
        if hint > STEP_PX && self.trace.len() < POINTS_MAX / COARSE_SHARE {
            step = path.trace(view, range, &mut self.trace);
        }
        self.step_px = step;
        self.px_per_unit = scale;
        Some((step, Made::Whole))
    }
}

/// What a drag on the view does, decided where it starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Drag {
    /// Scrubs the cursor along the path, from this sample.
    Scrub(usize),
    /// Pans the view.
    Pan,
}

/// The XY view: keep it between frames.
#[derive(Debug)]
pub struct XyView {
    link: ViewLink,
    /// The state of the context as last taken in.
    shared: Shared,
    /// Where the last frame drew the cursor.
    cursor: Option<Tick>,
    path: Option<XyLayer>,
    ghosts: Vec<XyLayer>,
    y_axis: YAxis,
    /// None until the first frame with a path fits it.
    transform: Option<XyTransform>,
    /// The traces kept for their room and their step: the path, the selected stretch, then each ghost.
    traces: Vec<Traced>,
    /// The time under the pointer this view last gave the context.
    skimmed: Option<Tick>,
    drag: Option<Drag>,
    cost: XyCost,
    look: XyLook,
    /// None on a clock that counts places: a beam's light then stays
    ticks_per_s: Option<f64>,
    /// The path's light, kept while it is drawn.
    beam: Option<Beam>,
    /// The flash before the afterglow, on a tube that has one.
    flash: Option<Beam>,
    /// The units of x and y, for the grid's texts.
    units: [String; 2],
    /// The grid as last drawn.
    grid: GridLayout,
    /// The constellation's level while its handle is dragged.
    dragged_level: Option<f64>,
    /// Whether the buttons and menus over the view are drawn.
    controls: bool,
    pace: Pace,
    /// The samples each light may take this frame.
    samples_max: usize,
    /// The part of the path the host has read, while it reads on.
    reading: Option<f32>,
    /// The view is the one that fits the paths: nobody moved it.
    is_fitted: bool,
}

impl XyView {
    /// A view linked to `ctx`, with no path yet, its paths' ticks those of `clock`; world y runs up.
    pub fn new(ctx: &ViewContext, clock: &Clock) -> Self {
        let link = ViewLink::new(ctx);
        let shared = ctx.get().1;
        Self {
            link,
            shared,
            cursor: None,
            path: None,
            ghosts: Vec::new(),
            y_axis: YAxis::Up,
            transform: None,
            traces: Vec::new(),
            skimmed: None,
            drag: None,
            cost: XyCost::default(),
            look: XyLook::default(),
            ticks_per_s: clock.ticks_per_second().map(|rate| {
                let (num, den) = rate.parts();
                num as f64 / den as f64
            }),
            beam: None,
            flash: None,
            units: [String::new(), String::new()],
            grid: GridLayout::default(),
            dragged_level: None,
            controls: true,
            pace: Pace::default(),
            samples_max: LIT_SAMPLES_MAX,
            reading: None,
            is_fitted: false,
        }
    }

    /// How the view draws its path.
    pub fn look(&self) -> XyLook {
        self.look
    }

    /// Draws the path as `look` from the next frame on, as the host's layout saved it
    /// ([LayoutOwned::xy_look](eventfull_view::LayoutOwned::xy_look)).
    pub fn set_look(&mut self, look: XyLook) {
        self.look = look;
    }

    /// The path's light as last drawn; none while it draws as lines.
    pub fn beam(&self) -> Option<&Beam> {
        self.beam.as_ref()
    }

    /// The light of a tube's flash as last drawn, over [Self::beam]'s afterglow; none for a tube without one.
    pub fn flash(&self) -> Option<&Beam> {
        self.flash.as_ref()
    }

    /// The grid as last drawn.
    pub fn grid(&self) -> &GridLayout {
        &self.grid
    }

    /// Writes the grid's values with these units, as the series of x and y write theirs; empty for plain numbers.
    pub fn set_units(&mut self, x: impl Into<String>, y: impl Into<String>) {
        self.units = [x.into(), y.into()];
    }

    /// Whether the view shows its buttons and menus; off for a small view whose look the host sets.
    pub fn set_controls(&mut self, shown: bool) {
        self.controls = shown;
    }

    /// What the screen draws with in a host of `theme`, for a host's background. As the tube, it is a dark screen under a
    /// tube's light, or `theme` as it is while the path is in its own colour, draws as lines, or has no GPU to glow on
    /// (`can_glow`). A screen chosen by itself has its own ground, with inks and light readable on it.
    pub fn screen_theme(&self, theme: &Theme, can_glow: bool) -> Theme {
        screen::theme_of(&self.look, theme, can_glow)
    }

    /// Shows `path` as the current run's, or none; a view that showed none fits it at its next frame. The next frame
    /// traces it whole: a path that only grows is grown in place through [Self::path_mut] instead.
    pub fn set_path(&mut self, path: Option<XyLayer>) {
        if self.path.is_none() {
            self.transform = None;
        }
        self.path = path;
        self.drag = None;
        (self.beam, self.flash) = (None, None);
        for t in self.traces.iter_mut().take(2) {
            long::forget(t);
        }
    }

    /// Says that the host still reads the path and has this part of it, 0 to 1; none once it is whole. Until then a view
    /// nobody moved keeps fitting the path as it grows.
    pub fn set_reading(&mut self, done: Option<f32>) {
        self.reading = done;
    }

    /// What the view says about its path while it does not show all of it, as of the last frame.
    pub fn notes(&self) -> Vec<XyNote> {
        long::notes(&self.cost, self.reading, &self.pace)
    }

    /// Shows `ghosts`, other runs' paths, dimmed under the current one.
    pub fn set_ghosts(&mut self, ghosts: Vec<XyLayer>) {
        self.ghosts = ghosts;
        for t in self.traces.iter_mut().skip(2) {
            long::forget(t);
        }
    }

    /// The current run's path.
    pub fn path(&self) -> Option<&XyLayer> {
        self.path.as_ref()
    }

    /// The current run's path, to grow in place ([XyPath::push], [XyRead::read_on](eventfull_view::xy::XyRead::read_on)):
    /// the next frame traces only the samples it grew by. A path another holder shares is copied first.
    pub fn path_mut(&mut self) -> Option<&mut XyPath> {
        self.path.as_mut().map(|l| Arc::make_mut(&mut l.path))
    }

    /// The ghosts.
    pub fn ghosts(&self) -> &[XyLayer] {
        &self.ghosts
    }

    /// Makes world y run up or down on screen from the next frame on, and fits the paths again.
    pub fn set_y_axis(&mut self, y: YAxis) {
        if y != self.y_axis {
            self.y_axis = y;
            self.transform = None;
        }
    }

    /// World to screen as last shown; None before a frame with a path.
    pub fn transform(&self) -> Option<XyTransform> {
        self.transform
    }

    /// Shows the world through `t` from the next frame on.
    pub fn set_transform(&mut self, t: XyTransform) {
        self.transform = Some(t);
        self.is_fitted = false;
    }

    /// Fits the paths in the view at the next frame.
    pub fn fit(&mut self) {
        self.transform = None;
    }

    /// What the paths of the last frame cost.
    pub fn cost(&self) -> XyCost {
        self.cost
    }

    /// Where the last frame drew the cursor: while another view plays, where its playhead stood at that frame.
    pub fn cursor(&self) -> Option<Tick> {
        self.cursor
    }

    /// The context's state as the view last took it in.
    pub fn shared(&self) -> &Shared {
        &self.shared
    }

    /// The height of a view in `rect` that a fit fills: the controls' row stays free, and as much below, so the path
    /// keeps the middle of the grid. A view too low for that is filled whole.
    fn fit_height_px(&self, rect: Rect) -> f32 {
        let free = 2.0 * controls::ROOM_PX;
        if self.controls && rect.height() > 2.0 * free {
            rect.height() - free
        } else {
            rect.height()
        }
    }

    /// The rectangle holding every path.
    fn bounds(&self) -> Option<Bounds> {
        self.path.iter().chain(&self.ghosts).filter_map(|l| l.path.bounds()).reduce(Bounds::union)
    }

    /// Shows the view in `rect` and takes this frame's input; `background` draws the host's world under the paths, such
    /// as a maze, through the frame's transform. `beams` draws the phosphor; without it the path draws as lines.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        (theme, beams): (&Theme, Option<&mut dyn BeamProvider>),
        background: Option<Background<'_>>,
    ) -> XyResponse {
        crate::marks::input(ui.ctx());
        let _marked = logweaver_marks::span!("timeline.xy.frame");
        if let Some(s) = self.link.take() {
            self.shared = s;
        }
        let response = ui.allocate_rect(rect, Sense::click_and_drag());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Unknown, true, "XY view"));
        let size = [f64::from(rect.width()), f64::from(self.fit_height_px(rect))];
        let fitted = self.bounds().and_then(|b| XyTransform::fit(b, size, self.y_axis));
        let kept = self.transform.filter(|_| !(self.reading.is_some() && self.is_fitted));
        self.is_fitted |= kept.is_none() && fitted.is_some();
        let transform = kept.or(fitted).unwrap_or_else(|| default_transform(self.y_axis));
        let mut frame = XyFrame { rect, transform };
        let (cursor_moved, hovered) = self.input(ui, &response, &mut frame, fitted);
        self.is_fitted &= frame.transform == transform;
        self.transform = Some(frame.transform);
        // by the clock of the view that plays, at this window's own rate, whenever that one last drew
        let playhead = self.shared.playhead();
        self.cursor = playhead.at;
        if playhead.moves {
            ui.ctx().request_repaint();
        }
        let painter = ui.painter_at(rect);
        let can_glow = beams.is_some();
        let screen = self.screen_theme(theme, can_glow);
        painter.rect_filled(rect, 0.0, screen.colors.bg);
        if let Some(draw) = background {
            draw(&painter, &frame);
        }
        self.lay_out_grid(&frame);
        grid::paint(&painter, &screen, rect.center(), &self.grid, self.look.grid.strength);
        self.samples_max = self.pace.share(frame_time(ui), self.cost.took);
        self.paint(&painter, (&screen, beams), &frame, theme.colors.surface);
        self.pace.end(self.cost.unfinished);
        if self.cost.unfinished > 0 {
            ui.ctx().request_repaint();
        }
        let look_changed = self
            .controls
            .then(|| self.show_controls(ui, &painter, (theme, &screen), &frame, can_glow))
            .flatten();
        long::say(ui, &painter, &screen, (rect, self.grid.labels_below), &self.notes());
        XyResponse { response, cursor_moved, hovered, look_changed }
    }

    /// The handle and the row of controls over the view: the handle in the `screen`'s colours, the row in the app's
    /// `theme`. The look when a person changed it.
    fn show_controls(
        &mut self,
        ui: &mut Ui,
        painter: &Painter,
        (theme, screen): (&Theme, &Theme),
        frame: &XyFrame,
        can_glow: bool,
    ) -> Option<XyLook> {
        let levelled = self.level_handle(ui, painter, screen, frame);
        let now = controls::Now { look: self.look, can_glow, has_path: self.bounds().is_some() };
        let (look, fit) = controls::show(ui, theme, frame.rect, now);
        let chosen = look != self.look;
        self.look = look;
        if fit {
            self.transform = None;
        }
        if fit || chosen {
            ui.ctx().request_repaint();
        }
        (levelled || chosen).then_some(self.look)
    }

    /// Lays out the look's grid for `frame`; a constellation without a level of its own takes the path's.
    fn lay_out_grid(&mut self, frame: &XyFrame) {
        let look = self.look.grid;
        let modulation = look.modulation.known();
        let kind = if look.strength == 0 { XyGrid::None } else { look.kind.known() };
        let fitted = || self.path.as_ref().and_then(|l| modulation.fitted_level(&l.path));
        let level = if kind == XyGrid::Constellation {
            self.dragged_level.or(look.level).or_else(fitted).unwrap_or(1.0)
        } else {
            1.0
        };
        self.grid = GridLayout::new(
            kind,
            &GridInput {
                transform: &frame.transform,
                size_px: [f64::from(frame.rect.width()), f64::from(frame.rect.height())],
                units: [&self.units[0], &self.units[1]],
                modulation,
                level,
            },
        );
    }

    /// The handle that scales a constellation's grid: a drag sets its level, a double-click fits it to the path again. True
    /// when the look changed, a drag as it ends.
    fn level_handle(&mut self, ui: &Ui, painter: &Painter, theme: &Theme, frame: &XyFrame) -> bool {
        let at = self.grid.handle.map(|p| frame.rect.center() + vec2(p[0], p[1]));
        let Some(at) = at.filter(|p| self.dragged_level.is_some() || frame.rect.contains(*p)) else {
            self.dragged_level = None;
            return false;
        };
        let place = Rect::from_center_size(at, vec2(HANDLE_REACH_PX, HANDLE_REACH_PX));
        let r = ui.interact(place, ui.scope_id().with("eventfull-xy-level"), Sense::click_and_drag());
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Unknown, true, "Constellation level"));
        if r.dragged()
            && let Some(p) = r.interact_pointer_pos()
        {
            let level = frame.to_world(p)[0].abs();
            if level.is_finite() && level > 0.0 {
                self.dragged_level = Some(level);
                ui.ctx().request_repaint();
            }
        }
        let c = &theme.colors;
        let fill = if r.hovered() || r.dragged() { c.accent } else { c.ink2 };
        painter.rect(
            Rect::from_center_size(at, vec2(HANDLE_PX, HANDLE_PX)),
            0.0,
            fill,
            Stroke::new(1.0, c.bg),
            egui::StrokeKind::Outside,
        );
        let before = self.look.grid.level;
        if !r.dragged()
            && let Some(level) = self.dragged_level.take()
        {
            self.look.grid.level = Some(level);
        }
        if r.double_clicked() {
            self.look.grid.level = None;
        }
        ve_theme::Tip::new("Constellation level")
            .text("Drag to scale the decision grid to the symbols; double-click fits it to the path's power")
            .show(r.on_hover_cursor(egui::CursorIcon::ResizeNeSw));
        self.look.grid.level != before
    }

    /// The pointer's work this frame: zoom, pan, a click or a drag on the path, and the skim; the cursor put and the
    /// sample under the pointer.
    fn input(&mut self, ui: &Ui, response: &Response, frame: &mut XyFrame, fitted: Option<XyTransform>) -> (Option<Tick>, Option<usize>) {
        if let Some(p) = response.hover_pos() {
            zoom(ui, frame, p);
        }
        let path = self.path.as_ref().map(|l| Arc::clone(&l.path));
        let reach = f64::from(REACH_PX) / frame.transform.px_per_unit();
        let near = |at: Pos2, frame: &XyFrame| path.as_ref().and_then(|p| p.nearest(frame.to_world(at), reach));
        let mut put = self.drag_on(ui, response, frame, path.as_deref());
        let clicked = response.clicked().then(|| response.interact_pointer_pos()).flatten();
        if let Some(i) = clicked.and_then(|p| near(p, frame)) {
            put = Some(i);
        } else if response.double_clicked()
            && let Some(t) = fitted
        {
            frame.transform = t;
        }
        let moved = put.and_then(|i| path.as_ref()?.tick(i)).filter(|t| self.shared.cursor != Some(*t));
        if let Some(t) = moved {
            self.link.push(|s| s.cursor = Some(t));
            self.shared.cursor = Some(t);
            ui.ctx().request_repaint();
        }
        let hovered = match self.drag {
            Some(Drag::Scrub(i)) => Some(i),
            Some(Drag::Pan) => None,
            None => response.hover_pos().and_then(|p| near(p, frame)),
        };
        self.skim(ui, hovered.and_then(|i| path.as_ref()?.tick(i)));
        (moved, hovered)
    }

    /// A drag: one starting on `path` with the primary button scrubs along it, any other pans; the sample a scrub is at.
    fn drag_on(&mut self, ui: &Ui, response: &Response, frame: &mut XyFrame, path: Option<&XyPath>) -> Option<usize> {
        let reach = f64::from(REACH_PX) / frame.transform.px_per_unit();
        if response.drag_started() {
            let from = ui.input(|i| i.pointer.press_origin()).and_then(|p| path?.nearest(frame.to_world(p), reach));
            self.drag = match from {
                Some(i) if response.dragged_by(PointerButton::Primary) => Some(Drag::Scrub(i)),
                _ => Some(Drag::Pan),
            };
        }
        if !response.dragged() {
            self.drag = None;
            return None;
        }
        match self.drag? {
            Drag::Pan => {
                let d = response.drag_delta();
                frame.transform = frame.transform.panned_px([f64::from(d.x), f64::from(d.y)]);
                None
            }
            Drag::Scrub(from) => {
                let p = response.interact_pointer_pos()?;
                let i = path?.nearest_along(frame.to_world(p), reach, from)?;
                self.drag = Some(Drag::Scrub(i));
                Some(i)
            }
        }
    }

    /// Gives the context the time under the pointer, None as it leaves the path; a change asks for another frame, so
    /// a view drawn before this one shows it.
    fn skim(&mut self, ui: &Ui, at: Option<Tick>) {
        if at == self.skimmed {
            return;
        }
        self.skimmed = at;
        self.shared.skim = self.link.set_skim(at);
        // spirit-level: allow(egui-repaint-every-frame) only when the skim changed, returned above otherwise
        ui.ctx().request_repaint();
    }

    /// The ghosts, the path, the selected stretch, the glass with `edge` outside its corners, and the marks: the cursor's
    /// pose, the ghosts' at its tick, the skim.
    fn paint(&mut self, painter: &Painter, (theme, beams): (&Theme, Option<&mut dyn BeamProvider>), frame: &XyFrame, edge: Color32) {
        let start = Instant::now();
        let c = &theme.colors;
        self.traces.resize_with(2 + self.ghosts.len(), Traced::default);
        let mut drawing = Drawing {
            painter,
            frame,
            view: TraceView {
                transform: frame.transform,
                size_px: [f64::from(frame.rect.width()), f64::from(frame.rect.height())],
                step_px: STEP_PX,
                points_max: POINTS_MAX,
            },
            beams,
            samples_max: self.samples_max,
            cost: XyCost::default(),
        };
        let (mine, ghosts) = self.traces.split_at_mut(2);
        for (g, t) in self.ghosts.iter().zip(ghosts.iter_mut()) {
            drawing.line(t, &g.path, 0..g.path.len(), Stroke::new(GHOST_PX, c.ink4));
        }
        let glows = drawing.beams.is_some() && self.path.is_some() && self.look.style.known() == XyStyle::Phosphor;
        if !glows {
            (self.beam, self.flash) = (None, None);
        }
        if let Some(l) = &self.path {
            let [path_trace, selection_trace] = mine else { return };
            if glows {
                long::forget(path_trace);
                let lit = Lit {
                    path: &l.path,
                    decay: self.ticks_per_s.map_or(Decay::NEVER, |rate| Decay::new(self.look.persistence, rate)),
                    now: self.cursor,
                };
                glow(&mut drawing, (&mut self.beam, &mut self.flash), (lit, self.ticks_per_s), (self.look, theme));
            } else {
                drawing.line(path_trace, &l.path, 0..l.path.len(), Stroke::new(PATH_PX, c.ink2));
            }
            let stretch = self.shared.selection.range().filter(|_| self.look.selection).map(|span| l.path.samples_in(span));
            match stretch.filter(|r| !r.is_empty()) {
                Some(r) => drawing.line(selection_trace, &l.path, r, Stroke::new(SELECTION_PX, c.accent)),
                None => long::forget(selection_trace),
            }
        }
        if let Some(glass) = glass(self.look, frame.rect, edge) {
            painter.extend(drawing.beams.and_then(|b| b.glass(&glass)));
        }
        self.cost = XyCost { took: start.elapsed(), ..drawing.cost };
        self.marks(painter, theme, frame);
    }

    /// The ghosts' poses and the cursor's at its tick, and the skim's ring.
    fn marks(&self, painter: &Painter, theme: &Theme, frame: &XyFrame) {
        let c = &theme.colors;
        if let Some(t) = self.cursor {
            for g in &self.ghosts {
                pose(painter, frame, (&g.path, g.path.sample_at(t)), (c.ink4, c.bg));
            }
        }
        let Some(l) = &self.path else { return };
        if let Some(i) = self.shared.skim.and_then(|s| l.path.sample_at(s.at))
            && let Some(p) = l.path.point(i)
        {
            painter.circle_stroke(frame.to_screen(p), RING_PX, Stroke::new(theme.sizes.emphasis_px, c.ink));
        }
        if let Some(t) = self.cursor {
            pose(painter, frame, (&l.path, l.path.sample_at(t)), (c.accent, c.bg));
        }
        if !self.ghosts.is_empty() {
            self.legend(painter, theme, frame.rect);
        }
    }

    /// The runs' names at the lower left: the current run's, then the ghosts'.
    fn legend(&self, painter: &Painter, theme: &Theme, rect: Rect) {
        let c = &theme.colors;
        let font = theme.caption_font();
        let current = if self.beam.is_some() { c.beam } else { c.ink2 };
        let lift = if self.grid.labels_below { LEGEND_LIFT_PX } else { 0.0 };
        let mut at = rect.left_bottom() + vec2(PAD_PX, -PAD_PX - lift);
        let rows = self
            .ghosts
            .iter()
            .rev()
            .map(|g| (g.name.as_str(), c.ink4))
            .chain(self.path.iter().map(|l| (l.name.as_str(), current)));
        for (name, color) in rows {
            let r = painter.text(at + vec2(14.0, 0.0), Align2::LEFT_BOTTOM, name, font.clone(), c.ink2);
            painter.line_segment([pos2(at.x, r.center().y), pos2(at.x + 10.0, r.center().y)], Stroke::new(2.0, color));
            at.y = r.top() - 2.0;
        }
    }
}

/// The part of a full glass `look` has.
fn glass_share(look: XyLook) -> f32 {
    f32::from(look.glass.min(100)) / 100.0
}

/// The glass of `look` over the view in `rect`, `edge` outside its corners; none for a flat screen.
fn glass(look: XyLook, rect: Rect, edge: Color32) -> Option<GlassFrame> {
    let share = glass_share(look);
    (share > 0.0).then(|| GlassFrame {
        rect,
        corner_px: share * CORNER_PX.min(rect.size().min_elem() * CORNER_SHARE),
        shade: share * CORNER_SHADE,
        edge,
    })
}

/// Draws the light of what is `lit`, on a clock of `ticks_per_s`, as `look` has it on the screen of `theme`: the afterglow,
/// and the flash of a tube that has one over it.
fn glow(
    drawing: &mut Drawing<'_, '_>,
    (beam, flash): (&mut Option<Beam>, &mut Option<Beam>),
    (lit, ticks_per_s): (Lit<'_>, Option<f64>),
    (look, theme): (XyLook, &Theme),
) {
    let c = &theme.colors;
    let all = 0..lit.path.len();
    // a last sample alone has no time to light its way: a dot shows it
    if let Some(p) = lit.path.lone_end() {
        drawing.painter.circle_filled(drawing.frame.to_screen(p), PATH_PX, c.beam);
    }
    let tube = look.tube.known();
    let shown = Shown {
        light: [c.beam, c.beam_hot],
        exposure: tube.brightness(),
        // a pale screen shows the trace as ink, which does not spread
        spread: if is_dark(c.bg) { glass_share(look) } else { 0.0 },
        line_px: None,
    };
    drawing.beam(beam, (lit, all.clone()), shown);
    if let (Some(light), Some(time)) = (tube.flash(), tube.flash_persistence(look.persistence)) {
        let lit = Lit {
            decay: ticks_per_s.map_or(Decay::NEVER, |rate| Decay::new(Some(time), rate)),
            ..lit
        };
        drawing.beam(flash, (lit, all), Shown { light: light_on(light, c.bg), ..shown });
    } else {
        *flash = None;
    }
}

/// The wheel and a pinch zoom about the pointer at `p`.
fn zoom(ui: &Ui, frame: &mut XyFrame, p: Pos2) {
    let factor = input::zoom_factor(ui, ui.scope_id().with("eventfull-xy-wheel-turn"));
    if factor != 1.0 {
        let d = p - frame.rect.center();
        frame.transform = frame.transform.zoomed_about([f64::from(d.x), f64::from(d.y)], factor);
    }
}

/// One point per world unit about the origin: the view before any path.
fn default_transform(y: YAxis) -> XyTransform {
    XyTransform::new([0.0, 0.0], 1.0, y).expect("finite numbers")
}

/// Draws the polylines of `trace` about `center` with `stroke`; a polyline of one point as a dot.
fn polylines(painter: &Painter, center: Pos2, trace: &Trace, stroke: Stroke) {
    for line in trace.polylines() {
        let points: Vec<Pos2> = line.iter().map(|p| center + vec2(p[0], p[1])).collect();
        match points.as_slice() {
            [one] => {
                painter.circle_filled(*one, stroke.width, stroke.color);
            }
            _ => {
                painter.add(Shape::line(points, stroke));
            }
        }
    }
}

/// The pose of sample `i` of `path`: an arrow along its heading, or a dot without one, filled `fill` with an `edge`.
fn pose(painter: &Painter, frame: &XyFrame, (path, i): (&XyPath, Option<usize>), (fill, edge): (Color32, Color32)) {
    let Some((i, p)) = i.and_then(|i| Some((i, path.point(i)?))) else {
        return;
    };
    let at = frame.to_screen(p);
    let Some(h) = path.heading(i) else {
        painter.circle(at, DOT_PX, fill, Stroke::new(1.0, edge));
        return;
    };
    let [dx, dy] = frame.transform.direction(h);
    let d = vec2(dx as f32, dy as f32);
    let n = vec2(-d.y, d.x);
    let (tip, half) = ARROW_PX;
    let back = at - d * (tip * 0.45);
    let points = vec![at + d * tip, back + n * half, back - n * half];
    painter.add(Shape::convex_polygon(points, fill, Stroke::new(1.0, edge)));
}

/// The time from the last frame to this one.
fn frame_time(ui: &Ui) -> Duration {
    Duration::try_from_secs_f32(ui.input(|i| i.unstable_dt)).unwrap_or_default()
}
