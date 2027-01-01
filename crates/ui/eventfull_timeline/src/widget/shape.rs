//! Selections drawn as shapes over the lanes (TL-207): the tool a drag draws with, a drawn shape turned into a selection
//! by the items it covers, its outline over the lanes, the keys that pick a tool or clear the selection, and the
//! selection's menu.
//!
//! | Input | Does |
//! |---|---|
//! | Alt+1, Alt+2, Alt+3, Alt+4, or a tool button in the readout bar | picks the time range, rectangle, lasso or free stroke |
//! | A drag on the lanes with a shape tool | draws the shape; it selects the items whose marks it covers |
//! | A drag from inside the selected shape | moves it along time; it selects the items it covers there (TL-295) |
//! | Escape, a click on an empty place of a lane, the × on the selection's chip | clears the selection |
//! | A right click on the selection, or on its chip | opens its menu: the host's entries, comment or the host's own in its place (TL-365), play, loop, zoom, copy, keep by a keep rule (TL-395), clear |
//!
//! The keys are the input map's (`select.range` .. `select.stroke`, `select.clear`): a host moves them there. A shape
//! keeps its outline in time and in fractions of its lanes, or values on a series lane, so a comment on it shows it
//! where it was drawn. While a shape tool is picked or a shape is selected, the window is drawn unrolled (TL-197).

use egui::{Button, Popup, Pos2, Rect, SetOpenCommand, Shape as EguiShape, Stroke, Ui};
use eventfull_core::{ItemRef, TrackId};
use eventfull_store::{TrackFacts, Tracks};
use eventfull_time::{FloatSecs, TickSpan};
use eventfull_view::arrange::{Arrangement, Slot, readout};
use eventfull_view::shape::{Across, SelectTool, Shape, ShapePiece, meets_rect};
use eventfull_view::{Orientation, SELECTION_ITEMS_MAX, Selection, Speed, TimeAxis, ViewState, WindowError};

use super::heads::LaneAction;
use super::keep::keep_labels;
use super::{EditEvent, Timeline, window};
use crate::frame::{Frame, PixelGrid};
use crate::lane::layout::LaneBody;
use crate::theme::Theme;

/// A host's entries in the selection's menu (TL-207), above the built-in ones; empty: none. Called while the menu is
/// open, with the selection.
pub type SelectionActions = Box<dyn Fn(&Selection) -> Vec<LaneAction> + Send>;

/// What the selection's menu names its built-in entries, as a screen reader and a test read them: the menu is the
/// selection's, so "it" is the selection.
pub mod menu_labels {
    /// Opens the composer on the selection.
    pub const COMMENT: &str = "Comment on it";
    /// Plays the selection's range from its start to its end.
    pub const PLAY: &str = "Play it";
    /// Plays the selection's range again and again until stopped (TL-212).
    pub const LOOP: &str = "Loop it";
    /// Stops a loop play of the selection (TL-212), in place of [LOOP] while it loops.
    pub const STOP_LOOP: &str = "Stop the loop";
    /// Fits the window to the selection's range.
    pub const ZOOM: &str = "Zoom to it";
    /// Puts the selection's start and end on the clipboard.
    pub const COPY: &str = "Copy its times";
    /// Clears the selection.
    pub const CLEAR: &str = "Clear it";
}

/// The widget's state of the shape tools.
#[derive(Default)]
pub(super) struct Shapes {
    /// What a selecting drag draws.
    pub(super) tool: SelectTool,
    /// The host's entries in the selection's menu.
    pub(super) actions: Option<SelectionActions>,
    /// The host's entries in place of the menu's Comment.
    comment_entries: Option<SelectionActions>,
    /// Where a play from the menu stops, while it plays.
    pub(super) play_stop: Option<TickSpan>,
    /// A shape a host handed in, selected on the next frame as a drawn one is.
    pending: Option<Shape>,
}

/// What the selection's menu chose.
enum Chosen {
    Host(String),
    Comment,
    Play(TickSpan),
    Loop,
    Zoom(TickSpan),
    Copy,
    Clear,
    Keep,
    KeepJustHappened,
}

/// What the shape tools did this frame.
#[derive(Default)]
pub(super) struct ShapeFrame {
    /// The selection changed: a shape drawn, or cleared.
    pub(super) selected: bool,
    /// The host's entry chosen in the selection's menu.
    pub(super) action: Option<String>,
    /// A play from the menu changed the transport.
    pub(super) transport: bool,
    /// What the menu kept by hand (TL-395).
    pub(super) edit: Option<EditEvent>,
}

impl Timeline {
    /// What a selecting drag on the lanes draws (TL-207).
    pub fn select_tool(&self) -> SelectTool {
        self.shapes.tool
    }

    /// Makes a selecting drag on the lanes draw `tool` from the next frame on (TL-207); the time range by default.
    pub fn set_select_tool(&mut self, tool: SelectTool) {
        self.shapes.tool = tool;
    }

    /// Puts `actions`' entries at the top of the selection's menu, from the next frame on (TL-207): commands of the host
    /// on the selection, such as a key applied to every item in it. [`TimelineResponse::selection_action`] reports the
    /// one chosen. None puts none.
    ///
    /// [`TimelineResponse::selection_action`]: super::TimelineResponse::selection_action
    pub fn set_selection_actions(&mut self, actions: Option<SelectionActions>) {
        self.shapes.actions = actions;
    }

    /// Puts `entries` in place of the menu's built-in Comment entry, from the next frame on (TL-365): a host with more
    /// than one kind of comment names each. [`TimelineResponse::selection_action`] reports the one chosen; one that
    /// opens the timeline's composer calls [`Self::comment_on_selection`]. None brings the built-in entry back.
    ///
    /// [`TimelineResponse::selection_action`]: super::TimelineResponse::selection_action
    pub fn set_comment_entries(&mut self, entries: Option<SelectionActions>) {
        self.shapes.comment_entries = entries;
    }

    /// Opens the composer on the view's selection in the next frame, as the menu's Comment does (TL-365); whether the
    /// commentary lane is on to open it.
    pub fn comment_on_selection(&mut self, ctx: &egui::Context) -> bool {
        let Some(c) = &mut self.comments else {
            return false;
        };
        c.ask_compose();
        ctx.request_repaint();
        true
    }

    /// Selects `shape` on the next frame as if it were drawn there (TL-207): with the items whose marks it covers on
    /// the lanes then on screen, its series pieces by their values. A host restores a selection with it, or a page
    /// shows one.
    pub fn select_shape(&mut self, shape: Shape) {
        self.shapes.pending = Some(shape);
    }

    /// The tool keys and the clear key pressed this frame, none while a text edit has the keys. Escape clears only a
    /// selection there is, after the comments and the editor took theirs.
    pub(super) fn shape_keys(&mut self, ui: &Ui, view: &mut ViewState) -> bool {
        if ui.ctx().memory(|m| m.focused().is_some()) {
            return false;
        }
        let own_tools = self.own_tools();
        for tool in SelectTool::ALL.into_iter().filter(|_| own_tools) {
            if crate::input::pressed(ui, tool.key_id()) {
                self.shapes.tool = tool;
            }
        }
        let clear = !view.selection().is_empty() && crate::input::pressed(ui, "select.clear");
        if clear {
            view.select(Selection::default());
        }
        clear
    }

    /// Where a play from the selection's menu stops while it plays, else `run`; let go once the transport stops or
    /// loops (TL-212).
    pub(super) fn play_stop(&mut self, view: &ViewState, run: Option<TickSpan>) -> Option<TickSpan> {
        if view.transport().playing().is_none() || view.transport().is_looping() {
            self.shapes.play_stop = None;
        }
        self.shapes.play_stop.or(run)
    }

    /// Whether the window is drawn unrolled for the shapes: a shape tool picked, or a shape selected.
    pub(super) fn shapes_unroll(&self, view: &ViewState) -> bool {
        self.shapes.tool.kind().is_some() || view.selection().shape().is_some()
    }

    /// The shape the window drew this frame selected by what it covers, the tool and clear buttons taken.
    pub(super) fn shape_frame(
        &mut self,
        view: &mut ViewState,
        (w, a, axis): (&window::WindowResponse, &Arrangement, &TimeAxis),
    ) -> ShapeFrame {
        let mut out = ShapeFrame::default();
        if let Some(t) = w.tools.tool {
            self.shapes.tool = t;
        }
        if w.tools.cleared && !view.selection().is_empty() {
            view.select(Selection::default());
            out.selected = true;
        }
        let pending = if w.drawn.is_none() { self.shapes.pending.take() } else { None };
        if let Some(shape) = w.drawn.as_ref().or(pending.as_ref()) {
            let shape = self.on_values(shape, a);
            let items = self.covered(&shape, view, (a, axis));
            let next = Selection::shaped(shape, items);
            if *view.selection() != next {
                view.select(next);
                out.selected = true;
            }
        }
        out
    }

    /// `shape` with its pieces on series lanes of `a` given values across.
    pub(super) fn on_values(&self, shape: &Shape, a: &Arrangement) -> Shape {
        shape.with_values(|t, (f0, f1)| {
            let Some(LaneBody::Series(lane)) = self.shown.track_body(t) else {
                return None;
            };
            let thick = f64::from(thick_of(a, t)?);
            lane.values_at((f0 * thick, f1 * thick))
        })
    }

    /// The items whose marks `shape` covers on its event lanes, at most [SELECTION_ITEMS_MAX]: a mark that would pass
    /// it is left out.
    fn covered(&mut self, shape: &Shape, view: &ViewState, (a, axis): (&Arrangement, &TimeAxis)) -> Vec<ItemRef> {
        let mut items: Vec<ItemRef> = Vec::new();
        for p in shape.pieces() {
            let Some(LaneBody::Events(lane)) = self.shown.track_body(p.track) else {
                continue;
            };
            let (Some(on), Some(thick)) = (self.shown.tracks.parts(p.track).next().map(TrackFacts::lane), thick_of(a, p.track)) else {
                continue;
            };
            let Some(points) = lane_points(p, view, axis, |y0, y1, y| (y0 + y * (y1 - y0)) * f64::from(thick)) else {
                continue;
            };
            for m in &lane.marks {
                let (r0, r1) = ([m.reach.0.min(m.along0), m.band.0], [m.reach.1.max(m.along1), m.band.1]);
                if !meets_rect(&points, shape.kind().closed(), r0, r1) {
                    continue;
                }
                let n = usize::try_from(m.ordinals.end - m.ordinals.start).unwrap_or(usize::MAX);
                if items.len().saturating_add(n) > SELECTION_ITEMS_MAX {
                    continue;
                }
                let by = (&self.request, &*self.shown.tracks);
                items.extend(self.list_layout.named(&self.store, by, (on, &m.ordinals)));
            }
        }
        items.sort_unstable();
        items.dedup();
        items
    }

    /// The selected shape's outlines on screen, a piece for each visible lane it lies on; empty without a shape.
    pub(super) fn outlines(&self, view: &ViewState, (origin, a, axis): (Pos2, &Arrangement, &TimeAxis)) -> Vec<window::Outline> {
        let mut out = Vec::new();
        for p in view.selection().shape().into_iter().flat_map(Shape::pieces) {
            let Some((_, slot)) = a.visible_slots().find(|(_, s)| s.track().is_some_and(|l| l.track == p.track)) else {
                continue;
            };
            let body = window::rect(origin, slot.body);
            let frame = Frame { rect: body, o: a.orientation, k: 1.0, pixels: PixelGrid::POINTS };
            let thick = f64::from(frame.thick());
            let series = match self.shown.track_body(p.track) {
                Some(LaneBody::Series(lane)) => Some(lane),
                _ => None,
            };
            let across = |y0: f64, y1: f64, y: f64| match (p.across, series) {
                (Across::Values(top, bottom), Some(lane)) => {
                    let (c0, c1) = lane.across_of((top, bottom)).unwrap_or((0.0, thick));
                    c0 + y * (c1 - c0)
                }
                _ => (y0 + y * (y1 - y0)) * thick,
            };
            let Some(points) = lane_points(p, view, axis, across) else {
                continue;
            };
            #[expect(clippy::cast_possible_truncation, reason = "points on the screen")]
            let points: Vec<Pos2> = points.iter().map(|&[x, y]| frame.pt(x, y as f32)).collect();
            let clip = window::rect(origin, a.clip_of(slot)).intersect(body);
            out.push(window::Outline { points, clip });
        }
        out
    }

    /// Paints the selected shape's outline over its lanes, each piece clipped to its lane's area.
    pub(super) fn paint_shape(&self, ui: &Ui, theme: &Theme, view: &ViewState, at: (Pos2, &Arrangement, &TimeAxis)) {
        let Some(shape) = view.selection().shape() else { return };
        let c = &theme.colors;
        let stroke = Stroke::new(1.5, c.accent);
        for window::Outline { points: screen, clip } in self.outlines(view, at) {
            let painter = ui.painter().with_clip_rect(clip);
            match shape.kind() {
                eventfull_view::shape::ShapeKind::Rect => {
                    let r = screen.iter().fold(Rect::NOTHING, |r, p| r.union(Rect::from_min_max(*p, *p)));
                    painter.rect(r, 0.0, c.wash, stroke, egui::StrokeKind::Inside);
                }
                eventfull_view::shape::ShapeKind::Lasso => {
                    painter.add(EguiShape::closed_line(screen, stroke));
                }
                eventfull_view::shape::ShapeKind::Stroke => {
                    painter.add(EguiShape::line(screen, stroke));
                }
            }
        }
    }

    /// The selection's menu: opened by a right click on the selection over the lanes, or on its chip; what it chose,
    /// done.
    ///
    /// # Errors
    ///
    /// A window the view refuses to zoom to.
    pub(super) fn selection_menu(
        &mut self,
        ui: &Ui,
        (area, w, on_bar): (&egui::Response, &window::WindowResponse, bool),
        view: &mut ViewState,
        (origin, a, axis): (Pos2, &Arrangement, &TimeAxis),
        can_comment: bool,
    ) -> Result<ShapeFrame, WindowError> {
        let mut out = ShapeFrame::default();
        let secondary = ui.input(|i| i.pointer.secondary_clicked());
        let on_chip = w.tools.chip_menu;
        // a bar over a kept stretch has a menu of its own (TL-395)
        let on_lanes = secondary
            && !on_bar
            && window::hover_pos(ui).is_some_and(|p| {
                window::rect(origin, a.lanes_area()).contains(p) && over_selection((view, &self.shown.tracks), (origin, a, axis), p)
            });
        let open = on_chip || on_lanes;
        let this = &*self;
        let (host, instead) = (&this.shapes.actions, &this.shapes.comment_entries);
        let picked = Popup::menu(area)
            .id(area.id.with("eventfull-selection-menu"))
            .open_memory(open.then_some(SetOpenCommand::Bool(true)))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .at_pointer_fixed()
            .show(|ui| {
                crate::theme::compact(ui);
                let entries = host.as_ref().map(|h| h(view.selection())).unwrap_or_default();
                let comment = match instead {
                    Some(own) => CommentEntry::Host(own(view.selection())),
                    None => CommentEntry::BuiltIn { can_comment },
                };
                let keeps = (this.keep_selection_off(view.selection()), this.just_happened_off());
                menu(ui, view, (&entries, &comment), keeps)
            })
            .and_then(|r| r.inner);
        match picked {
            None => {}
            Some(Chosen::Host(id)) => out.action = Some(id),
            Some(Chosen::Comment) => {
                self.comment_on_selection(ui.ctx());
            }
            Some(Chosen::Play(span)) => {
                view.set_cursor(Some(span.start()));
                if let Some(speed) = Speed::new(1) {
                    view.transport_mut().play(speed);
                }
                self.shapes.play_stop = Some(span);
                out.transport = true;
            }
            Some(Chosen::Loop) => out.transport = view.toggle_loop(),
            Some(Chosen::Zoom(span)) => view.fit(span)?,
            Some(Chosen::Copy) => {
                let fields = readout(view, &[], f32::INFINITY, &|_| 0.0, 0.0);
                if let Some(f) = fields.iter().find(|f| f.label == "selection") {
                    ui.ctx().copy_text(f.value.clone());
                }
            }
            Some(Chosen::Clear) => {
                view.select(Selection::default());
                out.selected = true;
            }
            Some(Chosen::Keep) => out.edit = Some(self.keep_selection(view)),
            Some(Chosen::KeepJustHappened) => out.edit = Some(self.keep_what_happened()),
        }
        Ok(out)
    }
}

/// What stands in the menu's place of Comment.
enum CommentEntry {
    /// The built-in entry, off while nothing takes a comment.
    BuiltIn { can_comment: bool },
    /// The host's entries.
    Host(Vec<LaneAction>),
}

/// The selection's menu: the host's `entries`, in their submenus as a lane's menu shows them (TL-226), then
/// `comment` and the built-in ones, each disabled saying why when it does nothing: of keeping it and of keeping what just
/// happened `keeps` says why.
fn menu(
    ui: &mut Ui,
    view: &ViewState,
    (entries, comment): (&[LaneAction], &CommentEntry),
    keeps: (Option<&str>, Option<&str>),
) -> Option<Chosen> {
    let selection = view.selection();
    let host: Vec<&LaneAction> = entries.iter().collect();
    let mut chosen = super::lane_menu::entries(ui, &host, 0).map(Chosen::Host);
    if !entries.is_empty() {
        ui.separator();
    }
    let range = selection.range();
    let no_range = "Only items are selected: select a range or draw a shape for its times.";
    let looping = view.transport().is_looping();
    let loop_off = (range.is_none_or(|r| r.start() >= r.end()) && !looping).then_some(no_range);
    match comment {
        CommentEntry::BuiltIn { can_comment } => {
            let off = (!can_comment).then_some("Comments are off: the host set no comment writer or editor.");
            if built_in_entry(ui, menu_labels::COMMENT, off) {
                chosen = Some(Chosen::Comment);
            }
        }
        CommentEntry::Host(own) => {
            let own: Vec<&LaneAction> = own.iter().collect();
            chosen = super::lane_menu::entries(ui, &own, 0).map(Chosen::Host).or(chosen);
        }
    }
    let built_in: [(&str, Option<&str>, Option<Chosen>); 7] = [
        (menu_labels::PLAY, range.is_none().then_some(no_range), range.map(Chosen::Play)),
        (if looping { menu_labels::STOP_LOOP } else { menu_labels::LOOP }, loop_off, Some(Chosen::Loop)),
        (menu_labels::ZOOM, range.is_none().then_some(no_range), range.map(Chosen::Zoom)),
        (menu_labels::COPY, range.is_none().then_some(no_range), Some(Chosen::Copy)),
        (keep_labels::KEEP_SELECTION, keeps.0, Some(Chosen::Keep)),
        (keep_labels::JUST_HAPPENED, keeps.1, Some(Chosen::KeepJustHappened)),
        (menu_labels::CLEAR, None, Some(Chosen::Clear)),
    ];
    for (label, off, then) in built_in {
        if built_in_entry(ui, label, off) {
            chosen = then;
        }
    }
    if chosen.is_some() {
        ui.close();
    }
    chosen
}

/// A built-in entry of the menu, disabled saying why while `off`; whether it was clicked.
pub(super) fn built_in_entry(ui: &mut Ui, label: &str, off: Option<&str>) -> bool {
    let resp = ui.add_enabled(off.is_none(), Button::new(label));
    match off {
        Some(why) => resp.on_disabled_hover_text(why),
        None => resp,
    }
    .clicked()
}

/// Whether screen point `p` lies on the selection: inside a piece's box of a shape, else in the range on a lane it
/// covers.
pub(super) fn over_selection((view, tracks): (&ViewState, &Tracks), (origin, a, axis): (Pos2, &Arrangement, &TimeAxis), p: Pos2) -> bool {
    let s = view.selection();
    let along = f64::from(a.along_at(p.x - origin.x, p.y - origin.y));
    let Some(k) = a.slot_across(p.x - origin.x, p.y - origin.y) else {
        return false;
    };
    let Some(slot) = a.slots.get(k) else { return false };
    let body = window::rect(origin, slot.body);
    let span_on = |span: TickSpan| {
        let s0 = axis.offset_of(view.clock(), span.start()).map(|s| axis.along_clamped(s));
        let s1 = axis.offset_of(view.clock(), span.end()).map(|s| axis.along_clamped(s));
        s0.zip(s1).is_some_and(|(a0, a1)| (a0..=a1).contains(&along))
    };
    if let Some(shape) = s.shape() {
        let across = f64::from(match a.orientation {
            Orientation::Horizontal => (p.y - body.top()) / body.height().max(1.0),
            Orientation::Vertical => (p.x - body.left()) / body.width().max(1.0),
        });
        return shape.pieces().iter().any(|q| {
            let inside = match q.across {
                Across::Lane(y0, y1) => (y0.min(y1)..=y0.max(y1)).contains(&across),
                Across::Values(..) => true,
            };
            slot.track().is_some_and(|l| l.track == q.track) && inside && span_on(q.span)
        });
    }
    let covers = slot.tracks().iter().any(|t| s.covers(tracks.track_of(*t).track));
    covers && s.range().is_some_and(span_on)
}

/// Piece `p`'s outline in points along the lanes and across its lane: along by the view's clock on `axis`, held to it;
/// across by `across(from, to, y)` of its extent's fractions `from` and `to` and the outline's `y`.
fn lane_points(p: &ShapePiece, view: &ViewState, axis: &TimeAxis, across: impl Fn(f64, f64, f64) -> f64) -> Option<Vec<[f64; 2]>> {
    let s0 = axis.offset_of(view.clock(), p.span.start())?;
    let s1 = axis.offset_of(view.clock(), p.span.end())?;
    let (y0, y1) = match p.across {
        Across::Lane(y0, y1) => (y0, y1),
        Across::Values(..) => (0.0, 1.0),
    };
    Some(p.outline.iter().map(|&[x, y]| [along_free(axis, s0 + (s1 - s0) * x), across(y0, y1, y)]).collect())
}

/// Points along `axis` at `s`, past its ends too at its scale there: a shape the window cuts keeps its proportions,
/// the painter's clip cutting it.
pub(super) fn along_free(axis: &TimeAxis, s: FloatSecs) -> f64 {
    let per_px = axis.s_per_px();
    if s.get() < axis.start().get() && per_px > 0.0 {
        axis.along_clamped(axis.start()) - (axis.start() - s).get() / per_px
    } else if s.get() > axis.end().get() && per_px > 0.0 {
        axis.along_clamped(axis.end()) + (s - axis.end()).get() / per_px
    } else {
        axis.along_clamped(s)
    }
}

/// The thickness of `track`'s first lane on screen: its slot's body across.
fn thick_of(a: &Arrangement, track: TrackId) -> Option<f32> {
    let s: &Slot = a.slots.iter().find(|s| s.track().is_some_and(|l| l.track == track))?;
    Some(match a.orientation {
        Orientation::Horizontal => s.body.height(),
        Orientation::Vertical => s.body.width(),
    })
}
