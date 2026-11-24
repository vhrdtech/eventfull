//! The timeline over a store: lanes from the track catalogue, laid out on a worker thread, drawn in the [window].
//!
//! [Timeline] follows the store through its worker: the worker keeps the [track catalogue](eventfull_store::Catalogue)
//! and lays out the lanes each frame asks for, while the frame draws the last list the worker finished. Lanes are
//! rebuilt only when the catalogue's version or the layout moves, never on new items, and the scroll keeps the first
//! lane in view where it was. Lane bodies go to the app's [SurfaceProvider]; the texts over them are drawn here.

mod glyphs;
mod reads;
mod worker;

use std::sync::Arc;

use egui::{Align2, Painter, Pos2, Rect, Sense, Shape, Ui, layers::ShapeIdx, vec2};
use eventfull_core::TrackId;
use eventfull_store::{ItemTimes, Store, TrackFacts, TrackShape, Tracks};
use eventfull_time::{ClockKey, TickSpan};
use eventfull_view::arrange::{self, Arrangement, Hit, Input, LaneSize, NarrowRuler, Slot, SlotKind};
use eventfull_view::lanes::{Lanes, TrackInfo};
use eventfull_view::{LayoutOwned, NO_SPANS, Orientation, TimeAxis, ViewState, Viewport, WindowError};

use eventfull_view::decode::{Decoders, Tooltip};
use eventfull_view::events::Mark;
pub use reads::LaneError;
use worker::{DrawList, HoverAsk, LaneAsk, LaneBody, Request, Worker};

use crate::surface::{Body, Surface, SurfaceProvider};
use crate::theme::Theme;
use crate::window::{self, LaneContent, Marker, WindowInput};
use crate::{events, series};

/// A lane's width with time running down, unless the layout sets one.
const LANE_COLUMN_PX: f32 = 110.0;

/// Why a timeline could not start.
#[derive(Debug)]
pub enum TimelineError {
    /// Its worker thread could not be spawned.
    Spawn(std::io::Error),
}

impl core::fmt::Display for TimelineError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Spawn(e) => write!(f, "spawning the timeline's worker: {e}"),
        }
    }
}

impl std::error::Error for TimelineError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Spawn(e) => Some(e),
        }
    }
}

/// How a timeline runs.
#[derive(Debug, Clone, Copy, Default)]
pub struct TimelineOptions {
    /// Run first on the worker thread: to register it with a profiler, or count what it allocates.
    pub worker_start: Option<fn()>,
}

/// What a frame of the timeline shows besides the store's lanes.
#[derive(Clone, Copy)]
pub struct Frame<'a> {
    /// The project's name in the toolbar.
    pub title: &'a str,
    /// The reference clock's name in the ruler's head.
    pub clock_name: &'a str,
    /// Point markers.
    pub markers: &'a [Marker<'a>],
    /// The run's extent, for the overview strip's window box.
    pub run: Option<TickSpan>,
    /// How a narrow window draws the ruler (S3).
    pub narrow_ruler: NarrowRuler,
}

/// What one frame of the timeline did.
#[derive(Debug, Clone)]
pub struct TimelineResponse {
    /// What the window's chrome did.
    pub window: window::WindowResponse,
    /// The track under the pointer, when it is over a lane.
    pub hovered: Option<TrackId>,
}

/// The timeline widget over a store: keep it between frames.
pub struct Timeline {
    worker: Worker,
    /// The list drawn, the newest the worker finished.
    shown: DrawList,
    /// The lanes, and what they were built from: the catalogue's version and the layout.
    lanes: Lanes,
    built: Option<(u64, LayoutOwned)>,
    /// This frame's request, kept for its room.
    request: Request,
    /// The tracks the newest request's lanes were arranged from.
    asked_from: Arc<Tracks>,
    /// Points scrolled across, and the lane at the top of the lanes' area with how far into it the scroll is.
    scroll: f32,
    anchor: Option<(TrackId, f32)>,
    /// The body of each lane on screen last frame.
    bodies: Vec<(TrackId, Rect)>,
}

impl Timeline {
    /// A timeline over `store`, whose worker asks `ctx` for a repaint when a new list is ready.
    ///
    /// # Errors
    ///
    /// The worker thread could not be spawned.
    pub fn new(store: Arc<Store>, ctx: &egui::Context, view: &ViewState) -> Result<Self, TimelineError> {
        Self::with_options(store, ctx, view, TimelineOptions::default())
    }

    /// [Self::new] with `options`.
    ///
    /// # Errors
    ///
    /// The worker thread could not be spawned.
    pub fn with_options(store: Arc<Store>, ctx: &egui::Context, view: &ViewState, options: TimelineOptions) -> Result<Self, TimelineError> {
        let worker = Worker::start(store, ctx.clone(), options.worker_start).map_err(TimelineError::Spawn)?;
        Ok(Self {
            worker,
            shown: DrawList::new(Arc::default()),
            asked_from: Arc::default(),
            lanes: Lanes::default(),
            built: None,
            request: Request {
                clock: view.clock().clone(),
                window: view.window(),
                along_px: 0.0,
                orientation: Orientation::Horizontal,
                cursor: None,
                labels: true,
                font: (egui::FontId::default(), 0.0),
                lanes: Vec::new(),
                hover: None,
                decoders: worker::DecodersRef::default(),
            },
            scroll: 0.0,
            anchor: None,
            bodies: Vec::new(),
        })
    }

    /// The lanes as last built.
    pub fn lanes(&self) -> &Lanes {
        &self.lanes
    }

    /// The tracks of the list drawn.
    pub fn tracks(&self) -> &Arc<Tracks> {
        &self.shown.tracks
    }

    /// Whether the list drawn answers the newest request, arranged from the tracks it holds: nothing is being laid out,
    /// and the next frame asks nothing new unless the view or the layout moves.
    pub fn settled(&self) -> bool {
        self.shown.answered != 0 && self.shown.answered == self.worker.asked() && Arc::ptr_eq(&self.shown.tracks, &self.asked_from)
    }

    /// Takes the newest list the worker finished, waiting up to `timeout` for one; true when the list drawn then answers
    /// the newest request. For hosts that draw on demand and for tests: a frame never waits.
    pub fn settle(&mut self, timeout: std::time::Duration) -> bool {
        if !self.settled() && self.worker.wait(timeout) {
            self.worker.take(&mut self.shown);
        }
        self.settled()
    }

    /// Waits up to `timeout` for the worker to finish a list the next frame takes; true when one is there.
    pub fn wait(&self, timeout: std::time::Duration) -> bool {
        self.worker.wait(timeout)
    }

    /// Where the body of `track`'s lane was on screen last frame, if it was.
    pub fn lane_rect(&self, track: TrackId) -> Option<Rect> {
        self.bodies.iter().find(|(t, _)| *t == track).map(|(_, r)| *r)
    }

    /// The items under the pointer as last read: the lane's track, the mark's items, and the first of them read.
    pub fn hovered(&self) -> Option<(TrackId, core::ops::Range<u64>, &[ItemTimes])> {
        let h = &self.shown.hovered;
        h.ask.as_ref().map(|a| (a.track, a.ordinals.clone(), h.items.as_slice()))
    }

    /// The decoded lines of the items under the pointer as last read (TL-90).
    pub fn hovered_lines(&self) -> &Tooltip {
        &self.shown.hovered.tooltip
    }

    /// Decodes the items of event lanes by `decoders` from the next frame on: their labels, colour categories and
    /// tooltip lines. Until then, and without it, items show as text or hex.
    pub fn set_decoders(&mut self, decoders: Arc<Decoders>) {
        self.request.decoders = worker::DecodersRef(decoders);
    }

    /// The body of `track`'s lane as last laid out.
    pub fn body(&self, track: TrackId) -> Option<Body<'_>> {
        match self.shown.lanes.get(&track)? {
            LaneBody::Events(lane) => Some(Body::Events(lane)),
            LaneBody::Series(lane) => Some(Body::Series(lane)),
            LaneBody::Empty | LaneBody::Failed(_) => None,
        }
    }

    /// Why the lane of `track` was not laid out, if it was not.
    pub fn lane_error(&self, track: TrackId) -> Option<&LaneError> {
        match self.shown.lanes.get(&track) {
            Some(LaneBody::Failed(e)) => Some(e),
            _ => None,
        }
    }

    /// Shows the timeline in `rect` and takes this frame's input; `layout` gains the window's switches and folds.
    ///
    /// # Errors
    ///
    /// A window the view refuses to pan or zoom to.
    #[expect(clippy::too_many_arguments, reason = "a frame's inputs, each its own")]
    pub fn show(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        theme: &Theme,
        view: &mut ViewState,
        layout: &mut LayoutOwned,
        frame: &Frame<'_>,
        provider: Option<&mut dyn SurfaceProvider>,
    ) -> Result<TimelineResponse, WindowError> {
        self.worker.take(&mut self.shown);
        self.upkeep(layout, view.clock().key());
        let o = layout.arrangement.orientation;
        let sizes = window::sizes(theme, o);
        let tracks = Arc::clone(&self.shown.tracks);
        let lane = |t: TrackId, px: Option<u16>| lane_size(theme, tracks.get(t), px, o);
        let mut a = self.arrange(layout, frame.narrow_ruler, (rect, &sizes), &lane);
        if let Some((track, into)) = self.anchor
            && let Some(s) = a.slots.iter().find(|s| s.track() == Some(track))
            && (s.across0 + into - a.scroll.offset).abs() > f32::EPSILON
        {
            self.scroll = s.across0 + into;
            a = self.arrange(layout, frame.narrow_ruler, (rect, &sizes), &lane);
        }
        self.scroll = a.scroll.offset;
        self.anchor = a.visible_slots().find_map(|(_, s)| s.track().map(|t| (t, a.scroll.offset - s.across0)));
        let Some(vp) = Viewport::new(f64::from(a.along_len())) else {
            return Err(WindowError::NotPositive);
        };
        let axis = TimeAxis::new(view.clock(), view.window(), vp, NO_SPANS, eventfull_view::IdleMode::Folded)?;
        self.bodies.clear();
        self.bodies
            .extend(a.visible_slots().filter_map(|(_, s)| s.track().map(|t| (t, window::rect(rect.min, s.body)))));
        let pointer = ui.input(|i| i.pointer.hover_pos()).and_then(|p| a.hit(p.x - rect.min.x, p.y - rect.min.y));
        self.ask(&a, view, theme, pointer.as_ref());
        let area = ui.allocate_rect(rect, Sense::hover());
        let input = WindowInput {
            arrangement: &a,
            axis: &axis,
            title: frame.title,
            clock_name: frame.clock_name,
            markers: frame.markers,
            data: NO_SPANS,
            idle: NO_SPANS,
            run: frame.run,
            readout: &[],
        };
        let mut content = Content { theme, list: &self.shown, provider, reserved: None };
        let w = window::show(ui, rect.min, theme, view, &input, &mut content, &mut self.scroll)?;
        content.finish(ui.painter());
        if let Some(o) = w.orientation {
            layout.arrangement.orientation = o;
        }
        if let Some(s) = w.ruler_style {
            layout.ruler_style = s;
        }
        if let Some(key) = &w.toggled {
            let folded = layout.is_collapsed(key);
            layout.set_collapsed(key, !folded);
        }
        let hovered = match &w.hover {
            Some(Hit::Lane { slot, .. } | Hit::Head(slot)) => a.slots.get(*slot).and_then(Slot::track),
            _ => None,
        };
        let h = &self.shown.hovered;
        if h.ask.is_some() && h.ask == self.request.hover && !h.items.is_empty() {
            area.on_hover_ui_at_pointer(|ui| tooltip(ui, theme, view.clock(), h));
        }
        Ok(TimelineResponse { window: w, hovered })
    }

    /// Rebuilds the lanes when the catalogue's version or the layout moved.
    fn upkeep(&mut self, layout: &LayoutOwned, reference: ClockKey) {
        let tracks = &self.shown.tracks;
        if self.built.as_ref().is_some_and(|(v, l)| *v == tracks.version() && l == layout) {
            return;
        }
        let infos: Vec<TrackInfo> = tracks.facts().map(info).collect();
        self.lanes = eventfull_view::lanes::build(&infos, layout, reference, |from, to| tracks.has_path(from, to));
        self.built = Some((tracks.version(), layout.clone()));
    }

    fn arrange(
        &self,
        layout: &LayoutOwned,
        narrow_ruler: NarrowRuler,
        (rect, sizes): (Rect, &arrange::Sizes),
        lane: &dyn Fn(TrackId, Option<u16>) -> LaneSize,
    ) -> Arrangement {
        arrange::arrange(&Input {
            settings: layout.arrangement,
            ruler_style: layout.ruler_style,
            narrow_ruler,
            size: [rect.width(), rect.height()],
            sizes,
            lanes: &self.lanes,
            lane,
            scroll: self.scroll,
        })
    }

    /// Asks the worker for the visible lanes of `a`.
    fn ask(&mut self, a: &Arrangement, view: &ViewState, theme: &Theme, pointer: Option<&Hit>) {
        let hover = pointer.and_then(|p| self.under(a, p));
        let r = &mut self.request;
        if r.clock != *view.clock() {
            r.clock.clone_from(view.clock());
        }
        r.hover = hover;
        r.window = view.window();
        r.along_px = f64::from(a.along_len());
        r.orientation = a.orientation;
        r.cursor = view.cursor();
        r.font = (theme.label_font(), events::line_px(theme));
        r.lanes.clear();
        r.lanes.extend(a.visible_slots().filter_map(|(_, s)| {
            let across_px = match a.orientation {
                Orientation::Horizontal => s.body.height(),
                Orientation::Vertical => s.body.width(),
            };
            s.track().map(|track| LaneAsk { track, across_px })
        }));
        if !Arc::ptr_eq(&self.asked_from, &self.shown.tracks) {
            self.asked_from = Arc::clone(&self.shown.tracks);
        }
        self.worker.ask(&self.request);
    }

    /// The mark of an event lane under `hit`: the nearest within [HOVER_REACH_PX] along.
    fn under(&self, a: &Arrangement, hit: &Hit) -> Option<HoverAsk> {
        let Hit::Lane { slot, along, .. } = *hit else { return None };
        let track = a.slots.get(slot)?.track()?;
        let Some(LaneBody::Events(lane)) = self.shown.lanes.get(&track) else {
            return None;
        };
        let along = f64::from(along);
        let gap = |m: &Mark| (m.along0 - along).max(along - m.along1).max(0.0);
        let m = lane.marks.iter().filter(|m| gap(m) <= HOVER_REACH_PX).min_by(|x, y| gap(x).total_cmp(&gap(y)))?;
        Some(HoverAsk { track, ordinals: m.ordinals.clone() })
    }
}

/// How far along from a mark the pointer still hovers it, in points.
const HOVER_REACH_PX: f64 = 3.0;

/// The tooltip of the items under the pointer: each item's start, length and flags, with each item's decoded lines, at most
/// [TOOLTIP_ITEMS_MAX](eventfull_view::decode::TOOLTIP_ITEMS_MAX).
fn tooltip(ui: &mut Ui, theme: &Theme, clock: &eventfull_time::Clock, h: &worker::Hovered) {
    let Some(ask) = &h.ask else { return };
    let count = ask.ordinals.end - ask.ordinals.start;
    if count > 1 {
        ui.label(egui::RichText::new(format!("{count} items")).font(theme.label_font()).strong());
    }
    let at = |t: i64| {
        clock
            .display(eventfull_time::Tick(t), eventfull_time::Rounding::NearestEven)
            .map_or_else(|| t.to_string(), |s| s.to_string())
    };
    for it in &h.items {
        let end = if it.end == it.start {
            String::new()
        } else {
            format!(" .. {}", at(it.end))
        };
        let flags = if it.flags == 0 {
            String::new()
        } else {
            format!("  flags {:#x}", it.flags)
        };
        let line = format!("#{}  {}{end}{flags}", it.ordinal, at(it.start));
        ui.label(egui::RichText::new(line).font(theme.tick_font()).color(theme.colors.ink));
        for d in h.tooltip.items().filter(|d| d.ordinal() == it.ordinal) {
            for (name, value) in d.lines() {
                let line = format!("    {name}  {value}");
                ui.label(egui::RichText::new(line).font(theme.tick_font()).color(theme.colors.ink2));
            }
        }
    }
    let shown = h.items.len() as u64;
    if count > shown {
        ui.label(
            egui::RichText::new(format!("and {} more", count - shown))
                .font(theme.tick_font())
                .color(theme.colors.ink3),
        );
    }
}

/// The lane facts as the lane builder takes them.
fn info(f: &TrackFacts) -> TrackInfo {
    TrackInfo { id: f.id, path: f.path.clone(), clock: f.clock }
}

/// A lane's size: the layout's, else by its kind.
fn lane_size(theme: &Theme, facts: Option<&TrackFacts>, px: Option<u16>, o: Orientation) -> LaneSize {
    let s = &theme.sizes;
    let series = matches!(facts.map(|f| &f.kind), Some(TrackShape::Series { .. }));
    let kind = match (o, series) {
        (Orientation::Horizontal, true) => s.lane_large_px,
        (Orientation::Horizontal, false) => s.lane_medium_px,
        (Orientation::Vertical, _) => LANE_COLUMN_PX,
    };
    LaneSize { across: px.map_or(kind, f32::from), tall_head: series }
}

/// The lanes of a frame, drawn from the worker's list.
struct Content<'a, 'p> {
    theme: &'a Theme,
    list: &'a DrawList,
    provider: Option<&'p mut dyn SurfaceProvider>,
    /// Where the provider's shape goes in paint order.
    reserved: Option<ShapeIdx>,
}

impl Content<'_, '_> {
    /// Puts the provider's shape where the bodies start.
    fn finish(&mut self, painter: &Painter) {
        if let (Some(p), Some(idx)) = (self.provider.as_deref_mut(), self.reserved)
            && let Some(shape) = p.finish()
        {
            painter.set(idx, shape);
        }
    }
}

impl LaneContent for Content<'_, '_> {
    fn head(&mut self, painter: &Painter, slot: &Slot, rect: Rect, o: Orientation) {
        let SlotKind::Track(t) = slot.kind else { return };
        let Some(facts) = self.list.tracks.get(t) else { return };
        let indent = if o == Orientation::Horizontal {
            f32::from(slot.depth) * 12.0
        } else {
            0.0
        };
        let glyph = if matches!(facts.kind, TrackShape::Series { .. }) {
            "~"
        } else {
            "◆"
        };
        let name = facts.path.last().map_or(facts.display.as_str(), String::as_str);
        let at: Pos2 = rect.left_top() + vec2(8.0 + indent, 6.0);
        painter.text(at, Align2::LEFT_TOP, format!("{glyph} {name}"), self.theme.label_font(), self.theme.colors.ink);
        if let Some(LaneBody::Series(lane)) = self.list.lanes.get(&t) {
            series::paint_value_axis(painter, rect, o, self.theme, lane);
        }
    }

    fn bodies(&mut self, painter: &Painter) {
        if let Some(p) = self.provider.as_deref_mut() {
            p.begin();
            self.reserved = Some(painter.add(Shape::Noop));
        }
    }

    fn body(&mut self, painter: &Painter, slot: &Slot, rect: Rect, o: Orientation, _axis: &TimeAxis) {
        let SlotKind::Track(track) = slot.kind else { return };
        let body = match self.list.lanes.get(&track) {
            Some(LaneBody::Events(lane)) => Body::Events(lane),
            Some(LaneBody::Series(lane)) => Body::Series(lane),
            Some(LaneBody::Failed(e)) => {
                let at = rect.left_center() + vec2(8.0, 0.0);
                painter.text(at, Align2::LEFT_CENTER, e.to_string(), self.theme.tick_font(), self.theme.colors.error);
                return;
            }
            Some(LaneBody::Empty) | None => return,
        };
        if let Some(p) = self.provider.as_deref_mut() {
            let clip = rect.intersect(painter.clip_rect());
            p.surface(self.theme, &Surface { track, rect, clip, orientation: o, body });
        }
        match body {
            Body::Events(lane) => {
                events::paint_texts(painter, rect, o, self.theme, lane);
            }
            Body::Series(lane) => series::paint_over(painter, rect, o, self.theme, lane),
        }
    }
}
