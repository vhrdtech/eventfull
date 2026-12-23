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
//! draws each path from [XyPath::trace]: its points grow with the path's length on screen and stop at
//! [POINTS_MAX] per path, never every sample.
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

use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{Align, Align2, Color32, Layout, Painter, PointerButton, Pos2, Rect, Response, Sense, Shape, Stroke, Ui, UiBuilder, pos2, vec2};
use eventfull_time::{Clock, Tick};
use eventfull_view::xy::{
    Beam, BeamInput, Bounds, Decay, GridInput, GridLayout, PERSISTENCE_CHOICES, Trace, TraceChange, TraceView, XyGrid, XyLook, XyPath,
    XyStyle, XyTransform, XyTube, YAxis, persistence_text,
};
use eventfull_view::{Shared, ViewContext, ViewLink};

use crate::input;
use crate::phosphor::{BeamFrame, BeamProvider};
use crate::theme::{Mode, Theme};

mod controls;
mod grid;

/// How near the path the pointer marks, clicks or drags a sample, in points.
pub const REACH_PX: f32 = 8.0;
/// The least distance between the points a path is drawn with, in points.
pub const STEP_PX: f64 = 1.0;
/// The most points one path draws in a frame before it draws at a coarser step.
pub const POINTS_MAX: usize = 16_384;
/// A trace at a kept step with fewer than this share of [POINTS_MAX] points starts again at [STEP_PX].
const COARSE_SHARE: usize = 4;
/// The Fit button's size and its distance from the view's corner.
const FIT_SIZE_PX: [f32; 2] = [36.0, 20.0];
const FIT_PAD_PX: f32 = 6.0;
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
#[derive(Debug, Clone, Copy, Default, PartialEq)]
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

impl From<Made> for TraceChange {
    fn from(made: Made) -> Self {
        match made {
            Made::Kept => Self::Kept,
            Made::On(_) => Self::Grown,
            Made::Whole => Self::Whole,
        }
    }
}

impl Traced {
    /// Forgets what the trace was drawn for: its path was replaced.
    fn forget(&mut self) {
        self.drawn = None;
    }

    /// Traces samples `range` of `path`; the step drawn at and how.
    ///
    /// In the view of the last frame, from the same first sample, the trace is kept, and a path grown since traces on
    /// over its new samples only ([XyPath::trace_on]). Otherwise it is drawn again whole: at the last frame's scale from
    /// the last frame's step, so a pan of a long path traces once, not once per step tried; a trace with fewer than a
    /// [COARSE_SHARE] of [POINTS_MAX] points there was coarser than it needs and starts again at [STEP_PX].
    fn trace(&mut self, path: &XyPath, view: &TraceView, range: core::ops::Range<usize>) -> (f64, Made) {
        if let Some((transform, size, held)) = &mut self.drawn
            && *transform == view.transform
            && *size == view.size_px
            && held.start == range.start
            && held.end <= range.end
        {
            if held.end == range.end {
                return (self.step_px, Made::Kept);
            }
            let grown = range.end - held.end;
            if path.trace_on(&TraceView { step_px: self.step_px, ..*view }, held.end, range.clone(), &mut self.trace) {
                held.end = range.end;
                return (self.step_px, Made::On(grown));
            }
        }
        let scale = view.transform.px_per_unit();
        let hint = if scale == self.px_per_unit {
            self.step_px.max(STEP_PX)
        } else {
            STEP_PX
        };
        let mut step = path.trace(&TraceView { step_px: hint, ..*view }, range.clone(), &mut self.trace);
        if hint > STEP_PX && self.trace.len() < POINTS_MAX / COARSE_SHARE {
            step = path.trace(view, range.clone(), &mut self.trace);
        }
        self.step_px = step;
        self.px_per_unit = scale;
        self.drawn = Some((view.transform, view.size_px, range));
        (step, Made::Whole)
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
    ticks_per_s: f64,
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
}

impl XyView {
    /// A view linked to `ctx`, with no path yet, its paths' ticks those of `clock`; world y runs up.
    pub fn new(ctx: &ViewContext, clock: &Clock) -> Self {
        let link = ViewLink::new(ctx);
        let shared = ctx.get().1;
        let (num, den) = clock.ticks_per_second().parts();
        Self {
            link,
            shared,
            path: None,
            ghosts: Vec::new(),
            y_axis: YAxis::Up,
            transform: None,
            traces: Vec::new(),
            skimmed: None,
            drag: None,
            cost: XyCost::default(),
            look: XyLook::default(),
            ticks_per_s: num as f64 / den as f64,
            beam: None,
            flash: None,
            units: [String::new(), String::new()],
            grid: GridLayout::default(),
            dragged_level: None,
            controls: true,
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

    /// What the screen draws with in a host of `theme`: a tube's own dark screen and light, or `theme` as it is while the
    /// path is in its own colour, draws as lines, or has no GPU to glow on (`can_glow`). For a host's background.
    pub fn screen_theme(&self, theme: &Theme, can_glow: bool) -> Theme {
        let glows = can_glow && self.look.style.known() == XyStyle::Phosphor;
        let Some(light) = self.look.tube.known().light().filter(|_| glows) else {
            return *theme;
        };
        let mut colors = Theme::of(Mode::Dark).colors;
        colors.beam = rgb(light.glow);
        colors.beam_hot = rgb(light.hot);
        Theme { mode: Mode::Dark, colors, ..*theme }
    }

    /// Shows `path` as the current run's, or none; a view that showed none fits it at its next frame. The next frame
    /// traces it whole: a path that only grows is grown in place through [Self::path_mut] instead.
    pub fn set_path(&mut self, path: Option<XyLayer>) {
        if self.path.is_none() {
            self.transform = None;
        }
        self.path = path;
        self.drag = None;
        for t in self.traces.iter_mut().take(2) {
            t.forget();
        }
    }

    /// Shows `ghosts`, other runs' paths, dimmed under the current one.
    pub fn set_ghosts(&mut self, ghosts: Vec<XyLayer>) {
        self.ghosts = ghosts;
        for t in self.traces.iter_mut().skip(2) {
            t.forget();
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
    }

    /// Fits the paths in the view at the next frame.
    pub fn fit(&mut self) {
        self.transform = None;
    }

    /// What the paths of the last frame cost.
    pub fn cost(&self) -> XyCost {
        self.cost
    }

    /// The context's state as the view last took it in.
    pub fn shared(&self) -> &Shared {
        &self.shared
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
        if let Some(s) = self.link.take() {
            self.shared = s;
        }
        let response = ui.allocate_rect(rect, Sense::click_and_drag());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, true, "XY view"));
        let size = [f64::from(rect.width()), f64::from(rect.height())];
        let fitted = self.bounds().and_then(|b| XyTransform::fit(b, size, self.y_axis));
        let transform = self.transform.or(fitted).unwrap_or_else(|| default_transform(self.y_axis));
        let mut frame = XyFrame { rect, transform };
        let (cursor_moved, hovered) = self.input(ui, &response, &mut frame, fitted);
        self.transform = Some(frame.transform);
        let painter = ui.painter_at(rect);
        let can_glow = beams.is_some();
        let screen = self.screen_theme(theme, can_glow);
        painter.rect_filled(rect, 0.0, screen.colors.bg);
        if let Some(draw) = background {
            draw(&painter, &frame);
        }
        self.lay_out_grid(&frame);
        grid::paint(&painter, &screen, rect.center(), &self.grid, self.look.grid.strength);
        self.paint(&painter, (&screen, beams), &frame);
        let look_changed = self
            .controls
            .then(|| self.show_controls(ui, &painter, (theme, &screen), &frame, can_glow))
            .flatten();
        XyResponse { response, cursor_moved, hovered, look_changed }
    }

    /// The handle, the buttons and the menus over the view: the handle in the `screen`'s colours, the rest in the app's
    /// `theme`. The look when a person changed it.
    fn show_controls(
        &mut self,
        ui: &mut Ui,
        painter: &Painter,
        (theme, screen): (&Theme, &Theme),
        frame: &XyFrame,
        can_glow: bool,
    ) -> Option<XyLook> {
        let rect = frame.rect;
        let levelled = self.level_handle(ui, painter, screen, frame);
        let fit = self.fit_button(ui, theme, rect);
        let switched = self.look_controls(ui, theme, Rect::from_min_max(rect.min, fit.left_bottom()), can_glow);
        let chosen = controls::show(ui, theme, rect, self.look, can_glow);
        if let Some(look) = chosen {
            self.look = look;
            ui.ctx().request_repaint();
        }
        (levelled || switched.is_some() || chosen.is_some()).then_some(self.look)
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
        let r = ui.interact(place, ui.id().with("eventfull-xy-level"), Sense::click_and_drag());
        r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, true, "Constellation level"));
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

    /// The ghosts, the path, the selected stretch and the marks: the cursor's pose, the ghosts' at its tick, the skim.
    fn paint(&mut self, painter: &Painter, (theme, beams): (&Theme, Option<&mut dyn BeamProvider>), frame: &XyFrame) {
        let start = Instant::now();
        let c = &theme.colors;
        let view = TraceView {
            transform: frame.transform,
            size_px: [f64::from(frame.rect.width()), f64::from(frame.rect.height())],
            step_px: STEP_PX,
            points_max: POINTS_MAX,
        };
        let layers = 2 + self.ghosts.len();
        self.traces.resize_with(layers, Traced::default);
        let mut cost = XyCost::default();
        let mut trace = |t: &mut Traced, path: &XyPath, range: core::ops::Range<usize>| {
            let (step, made) = t.trace(path, &view, range);
            match made {
                Made::Kept => {}
                Made::On(n) => cost.traced_on += n,
                Made::Whole => cost.traced_whole += 1,
            }
            cost.points += t.trace.len();
            cost.step_px = cost.step_px.max(step);
            made
        };
        let lines = |t: &Traced, stroke: Stroke| polylines(painter, frame.rect.center(), &t.trace, stroke);
        let (mine, ghosts) = self.traces.split_at_mut(2);
        for (g, t) in self.ghosts.iter().zip(ghosts.iter_mut()) {
            trace(t, &g.path, 0..g.path.len());
            lines(t, Stroke::new(GHOST_PX, c.ink4));
        }
        let beams = beams.filter(|_| self.path.is_some() && self.look.style.known() == XyStyle::Phosphor);
        if beams.is_none() {
            (self.beam, self.flash) = (None, None);
        }
        if let Some(l) = &self.path {
            let [path_trace, selection_trace] = mine else { return };
            let made = trace(path_trace, &l.path, 0..l.path.len());
            if let Some(beams) = beams {
                let input = BeamInput {
                    path: &l.path,
                    trace: &path_trace.trace,
                    change: made.into(),
                    view: &view,
                    decay: Decay::new(self.look.persistence, self.ticks_per_s),
                    now: self.shared.cursor,
                };
                // a sample alone has no time to light its way: a dot shows it
                for line in path_trace.trace.polylines() {
                    if let [p] = line {
                        painter.circle_filled(frame.rect.center() + vec2(p[0], p[1]), PATH_PX, c.beam);
                    }
                }
                let tube = self.look.tube.known();
                let light = (c.beam, c.beam_hot);
                painter.extend(glow(beams, &mut self.beam, &input, (frame.rect, light, tube)));
                if let (Some(flash), Some(time)) = (tube.flash(), tube.flash_persistence(self.look.persistence)) {
                    let input = BeamInput { decay: Decay::new(Some(time), self.ticks_per_s), ..input };
                    let light = (rgb(flash.glow), rgb(flash.hot));
                    painter.extend(glow(beams, &mut self.flash, &input, (frame.rect, light, tube)));
                } else {
                    self.flash = None;
                }
            } else {
                lines(path_trace, Stroke::new(PATH_PX, c.ink2));
            }
            if let Some(span) = self.shared.selection.range() {
                let r = l.path.samples_in(span);
                if !r.is_empty() {
                    trace(selection_trace, &l.path, r);
                    lines(selection_trace, Stroke::new(SELECTION_PX, c.accent));
                }
            }
        }
        cost.took = start.elapsed();
        self.cost = cost;
        self.marks(painter, theme, frame);
    }

    /// The ghosts' poses and the cursor's at its tick, and the skim's ring.
    fn marks(&self, painter: &Painter, theme: &Theme, frame: &XyFrame) {
        let c = &theme.colors;
        if let Some(t) = self.shared.cursor {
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
        if let Some(t) = self.shared.cursor {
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
        let mut at = rect.left_bottom() + vec2(FIT_PAD_PX, -FIT_PAD_PX - lift);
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

    /// The Fit button at the upper right; disabled, saying why, while no path is shown. Its place.
    fn fit_button(&mut self, ui: &mut Ui, theme: &Theme, rect: Rect) -> Rect {
        let at = Rect::from_min_size(
            pos2(rect.right() - FIT_PAD_PX - FIT_SIZE_PX[0], rect.top() + FIT_PAD_PX),
            vec2(FIT_SIZE_PX[0], FIT_SIZE_PX[1]),
        );
        let can = self.bounds().is_some();
        let mut child = ui.new_child(UiBuilder::new().max_rect(at));
        let button = egui::Button::new(egui::RichText::new("Fit").font(theme.ui_font())).min_size(at.size());
        let r = child
            .add_enabled(can, button)
            .on_hover_text("Fit the paths in the view (double-click off the path)")
            .on_disabled_hover_text("No path to fit: the view shows no samples");
        if r.clicked() {
            self.transform = None;
            ui.ctx().request_repaint();
        }
        at
    }

    /// The Phosphor switch and its persistence at the right end of `rect`; the look a person chose. Without a GPU to
    /// draw the light, and the persistence while the path draws as lines, they are disabled, saying why.
    fn look_controls(&mut self, ui: &mut Ui, theme: &Theme, rect: Rect, can_glow: bool) -> Option<XyLook> {
        let before = self.look;
        let on = self.look.style.known() == XyStyle::Phosphor;
        let place = Rect::from_min_max(pos2(rect.left(), rect.bottom() - FIT_SIZE_PX[1]), rect.max - vec2(FIT_PAD_PX, 0.0));
        let mut child = ui.new_child(UiBuilder::new().max_rect(place).layout(Layout::right_to_left(Align::Center)));
        child.spacing_mut().item_spacing.x = FIT_PAD_PX;
        let text = |s: String| egui::RichText::new(s).font(theme.ui_font());
        child.add_enabled_ui(can_glow && on, |ui| {
            let button = egui::Button::new(text(persistence_text(self.look.persistence))).min_size(vec2(0.0, FIT_SIZE_PX[1]));
            let (r, _) = egui::containers::menu::MenuButton::from_button(button).ui(ui, |ui| {
                for p in PERSISTENCE_CHOICES {
                    if ui.selectable_label(p == self.look.persistence, text(persistence_text(p))).clicked() {
                        self.look.persistence = p;
                        ui.close();
                    }
                }
            });
            r.on_hover_text("How long the phosphor glows: the time in which its light falls to a tenth")
                .on_disabled_hover_text("How long the phosphor glows: switch Phosphor on to set it");
        });
        let switch = egui::Button::selectable(on, text("Phosphor".to_owned()))
            .frame_when_inactive(true)
            .min_size(vec2(0.0, FIT_SIZE_PX[1]));
        let r = child
            .add_enabled(can_glow, switch)
            .on_hover_text("Draw the path as a CRT does: bright where it is slow or crosses itself, faint where it is fast")
            .on_disabled_hover_text("Phosphor is drawn on the GPU: it needs the app to run on eframe's wgpu renderer");
        if r.clicked() {
            self.look.style = if on { XyStyle::Lines } else { XyStyle::Phosphor };
        }
        (self.look != before).then(|| {
            ui.ctx().request_repaint();
            self.look
        })
    }
}

/// An opaque colour from its sRGB bytes.
fn rgb(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

/// Lights `beam` with `input`, whole when it was not lit before, and draws it in `rect` in the colours of its glow and its
/// core, as bright as `tube` is.
fn glow(
    beams: &mut dyn BeamProvider,
    beam: &mut Option<Beam>,
    input: &BeamInput<'_>,
    (rect, (colour, hot), tube): (Rect, (Color32, Color32), XyTube),
) -> Option<Shape> {
    let change = if beam.is_some() { input.change } else { TraceChange::Whole };
    let beam = beam.get_or_insert_default();
    beam.update(&BeamInput { change, ..*input });
    beams.beam(&BeamFrame { beam, rect, colour, hot, exposure: tube.brightness() })
}

/// The wheel and a pinch zoom about the pointer at `p`.
fn zoom(ui: &Ui, frame: &mut XyFrame, p: Pos2) {
    let factor = input::zoom_factor(ui, ui.id().with("eventfull-xy-wheel-turn"));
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
