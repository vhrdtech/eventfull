//! The view lanes (TL-202): the host's, registered by id, and the comment lane among them (MRK-5). Placed among the
//! lanes or in the pinned area (TRK-20), sized by the view and the layout, painted into a `Ui` in the window's pass over
//! the lanes, so their own widgets take the pointer over the window's, and hit for the card, the selection and snapping.

use std::collections::BTreeMap;

use egui::{Rect, Ui, UiBuilder};
use eventfull_core::{ActorId, ClockKey};
use eventfull_store::LaneTrack;
use eventfull_store::{Store, Tracks};
use eventfull_time::{Rounding, TickSpan};
use eventfull_view::arrange::LaneSize;
use eventfull_view::events::Focus;
use eventfull_view::lanes::ViewInfo;
use eventfull_view::{LayoutOwned, Orientation, ROWS_SHOWN_DEFAULT, TimeAxis, ViewState};

use super::LaneAction;
use super::calm::{Calm, Pace, Pick};
use super::comments::{COMMENTS_NAME, CommentLane, Commenting};
use crate::kept::Kept;
use crate::lane_view::{COMMENTS_VIEW, LaneView, ViewAt, ViewCx, ViewHit};
use crate::surface::Spotlight;
use crate::theme::Theme;

/// The views the host registered, in its order, and what this frame measured of every placed view.
#[derive(Default)]
pub(super) struct Views {
    list: Vec<(String, Box<dyn LaneView>)>,
    /// Counts the changes to `list`: the lanes are placed again after one.
    pub(super) revision: u64,
    /// Each placed view as measured this frame.
    pub(super) measured: Vec<Measured>,
    /// Each view lane's head and body on screen last frame, by id.
    pub(super) shown: Vec<(String, Rect, Rect)>,
    /// The dimming in each view lane of the host's items the pointer was on (TL-206), by id.
    calm: Vec<(String, Calm<()>)>,
}

/// What the view lane `id`, its body at `rect`, lights this frame when its view lights `focus`: calmed as a track's
/// lane is (TL-206).
fn calm_view(
    lanes: &mut Vec<(String, Calm<()>)>,
    ctx: &egui::Context,
    (id, rect, focus): (&str, Rect, Option<Focus>),
    (pace, theme): (Pace, &Theme),
) -> Option<Spotlight> {
    if focus.is_some() && !lanes.iter().any(|(l, _)| l == id) {
        lanes.push((id.to_owned(), Calm::default()));
    }
    let (_, calm) = lanes.iter_mut().find(|(l, _)| l == id)?;
    let pick = focus.map(|focus| Pick { lane: (), focus, torch: None, body: rect });
    if let Some(wait) = calm.frame(pace, pick, &theme.motion) {
        ctx.request_repaint_after(wait);
    }
    calm.spotlight(())
}

/// A view as measured before the lanes are arranged.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Measured {
    pub(super) id: String,
    /// What its head names it.
    pub(super) name: String,
    /// Its size by default, its rows' included, in points.
    pub(super) default_px: f32,
    /// The rows it lays out, and the rows it shows.
    pub(super) rows: (u16, u16),
    /// It takes the pointer itself.
    pub(super) takes_pointer: bool,
    /// It is one of time's strips: the plain wheel over it zooms while it is pinned (IX-26).
    pub(super) strip: bool,
    /// The tracks it shows.
    pub(super) sources: Vec<LaneTrack>,
    /// It asks for the pinned area by default.
    pub(super) pinned: bool,
    /// Its own entries in its lane's menu.
    pub(super) actions: Vec<LaneAction>,
}

impl Views {
    /// Registers `view` under `id`, in place of the one there; none removes it.
    pub(super) fn set(&mut self, id: &str, view: Option<Box<dyn LaneView>>) {
        let at = self.list.iter().position(|(i, _)| i == id);
        match (at, view) {
            (Some(i), Some(v)) => {
                if let Some(e) = self.list.get_mut(i) {
                    e.1 = v;
                }
            }
            (None, Some(v)) => self.list.push((id.to_owned(), v)),
            (Some(i), None) => {
                self.list.remove(i);
                self.calm.retain(|(c, _)| c != id);
            }
            (None, None) => return,
        }
        self.revision += 1;
    }

    /// Adds what the view `id` says of itself to the card over its head (TL-214): the comment lane's from `comments`
    /// while it is on.
    pub(super) fn head_tip(&self, comments: Option<&Commenting>, id: &str, ui: &mut Ui, theme: &Theme) {
        if id == COMMENTS_VIEW
            && let Some(c) = comments
        {
            c.head_tip(ui, theme);
        } else if let Some((_, v)) = self.list.iter().find(|(i, _)| i == id) {
            v.head_tip(ui, theme);
        }
    }

    /// The view registered under `id`.
    pub(super) fn get_mut(&mut self, id: &str) -> Option<&mut (dyn LaneView + 'static)> {
        self.list.iter_mut().find(|(i, _)| i == id).map(|(_, v)| v.as_mut())
    }

    /// Where each view goes, the comment lane first while `comments` is on, on clock `reference` unless it names its own.
    pub(super) fn infos(&self, comments: bool, reference: ClockKey) -> Vec<ViewInfo> {
        let mut out = Vec::with_capacity(self.list.len() + 1);
        if comments {
            out.push(ViewInfo {
                id: COMMENTS_VIEW.to_owned(),
                clock: reference,
                pinned: true,
                after: None,
            });
        }
        for (id, v) in &self.list {
            let p = v.place();
            out.push(ViewInfo {
                id: id.clone(),
                clock: p.clock.unwrap_or(reference),
                pinned: p.pinned,
                after: p.after,
            });
        }
        out
    }

    /// The ids of the views, the comment lane's first while `comments` is on.
    pub(super) fn ids(&self, comments: bool) -> Vec<String> {
        let first = comments.then(|| COMMENTS_VIEW.to_owned());
        first.into_iter().chain(self.list.iter().map(|(i, _)| i.clone())).collect()
    }

    /// Every view's id and name, the comment lane's while `comments` is on.
    pub(super) fn names(&self, comments: bool) -> impl Iterator<Item = (&str, &str)> {
        let first = comments.then_some((COMMENTS_VIEW, COMMENTS_NAME));
        first.into_iter().chain(self.list.iter().map(|(id, view)| (id.as_str(), view.name())))
    }

    /// The size of the view lane `id`: `px` a person gave it, else its own by default.
    pub(super) fn size(&self, id: &str, px: Option<u16>) -> LaneSize {
        let default = self.measured(id).map_or(0.0, |m| m.default_px);
        LaneSize {
            across: px.map_or(default, f32::from),
            tall_head: false,
            grows: px.is_none(),
            default_across: default,
        }
    }

    /// What this frame measured of the view `id`.
    pub(super) fn measured(&self, id: &str) -> Option<&Measured> {
        self.measured.iter().find(|m| m.id == id)
    }

    /// Whether a view on screen takes the pointer itself.
    pub(super) fn take_pointer(&self, shown: impl Iterator<Item = impl AsRef<str>>) -> bool {
        let mut shown = shown;
        shown.any(|id| self.measured(id.as_ref()).is_some_and(|m| m.takes_pointer))
    }
}

/// What every view's frame reads.
#[derive(Clone, Copy)]
pub(super) struct Reads<'a> {
    pub(super) store: &'a Store,
    pub(super) tracks: &'a Tracks,
    pub(super) theme: &'a Theme,
    pub(super) orientation: Orientation,
    /// The body of each track lane on screen.
    pub(super) bodies: &'a [(LaneTrack, Rect)],
    /// The lanes' area on screen, the pinned area's included.
    pub(super) lanes_area: Rect,
    /// The window's run: what the overview spans.
    pub(super) run: Option<TickSpan>,
}

impl<'a> Reads<'a> {
    /// What the views read this frame: the store and its tracks, the theme and orientation, the track lanes' bodies,
    /// the lanes' area and the window's run.
    pub(super) fn new(
        (store, tracks): (&'a Store, &'a Tracks),
        (theme, orientation): (&'a Theme, Orientation),
        bodies: &'a [(LaneTrack, Rect)],
        (lanes_area, run): (Rect, Option<TickSpan>),
    ) -> Self {
        Self { store, tracks, theme, orientation, bodies, lanes_area, run }
    }

    /// What the view lane at `p`, showing `rows`, reads this frame along `axis`.
    pub(super) fn cx<'c>(self, (p, rows): (Placed<'_>, u16), axis: &'c TimeAxis, pointer: Option<ViewAt>) -> ViewCx<'c>
    where
        'a: 'c,
    {
        ViewCx {
            store: self.store,
            tracks: self.tracks,
            theme: self.theme,
            orientation: self.orientation,
            rect: p.rect,
            clip: p.clip,
            axis,
            lanes: self.bodies,
            lanes_area: self.lanes_area,
            pointer,
            rows,
        }
    }
}

/// The views and the comment lane for one pass.
pub(super) struct Pass<'a> {
    pub(super) views: &'a mut Views,
    pub(super) comments: Option<CommentLane<'a>>,
    pub(super) reads: Reads<'a>,
}

/// The comment lane of `c` with the names `names` gives actors, posting while `can_post`.
pub(super) fn comment_lane<'a>(
    c: Option<&'a mut Commenting>,
    names: Option<&'a BTreeMap<ActorId, String>>,
    can_post: bool,
) -> Option<CommentLane<'a>> {
    c.map(|c| CommentLane { c, names, can_post })
}

/// Where a view lane lies and what of it shows.
#[derive(Debug, Clone, Copy)]
pub(super) struct Placed<'s> {
    pub(super) id: &'s str,
    pub(super) rect: Rect,
    pub(super) clip: Rect,
}

impl Pass<'_> {
    /// Runs `f` on the view `id`: the comment lane while it is on, else the host's.
    pub(super) fn with<R>(&mut self, id: &str, f: impl FnOnce(&mut dyn LaneView) -> R) -> Option<R> {
        if id == COMMENTS_VIEW
            && let Some(c) = &mut self.comments
        {
            return Some(f(c));
        }
        let v = self.views.get_mut(id)?;
        Some(f(v))
    }

    /// Measures every view of `ids` with `layout`'s rows, before the lanes are arranged.
    pub(super) fn measure(&mut self, ids: &[String], layout: &LayoutOwned) {
        let (theme, o) = (self.reads.theme, self.reads.orientation);
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            let def = layout.view(id);
            let fold = def.map_or((ROWS_SHOWN_DEFAULT, false), |d| (d.rows_shown_max(), d.rows_open));
            let m = self.with(id, |v| {
                let rows = v.rows();
                let shown = if fold.1 { rows } else { rows.min(fold.0) };
                let default_px = v.across_px(theme, o).max(f32::from(shown) * v.row_px(theme, o));
                Measured {
                    id: id.clone(),
                    name: v.name().to_owned(),
                    default_px,
                    rows: (rows, shown),
                    takes_pointer: v.takes_pointer(),
                    strip: v.strip(),
                    sources: v.sources().to_vec(),
                    pinned: v.place().pinned,
                    actions: v.actions(),
                }
            });
            out.extend(m);
        }
        self.views.measured = out;
    }

    /// The rows the view `id` shows this frame.
    fn rows(&self, id: &str) -> u16 {
        self.views.measured(id).map_or(0, |m| m.rows.1)
    }

    /// Paints the body of the view lane at `p` into a child of `ui` cut to its clip, along `axis`.
    pub(super) fn body(&mut self, ui: &mut Ui, view: &mut ViewState, p: Placed<'_>, axis: &TimeAxis) {
        let o = self.reads.orientation;
        let pointer = view_at(ui, view, (p.rect.intersect(p.clip), o, axis), p.rect);
        let mut child = ui.new_child(UiBuilder::new().max_rect(p.rect).id_salt(("eventfull-view-lane", p.id)));
        child.set_clip_rect(p.clip.intersect(ui.clip_rect()));
        let cx = self.reads.cx((p, self.rows(p.id)), axis, pointer);
        self.with(p.id, |v| v.paint(&mut child, &cx, view));
        self.record(p.id, None, Some(p.rect));
    }

    /// Draws the event lane the view at `p` laid out from its own items (TL-213), if it has one: its body through
    /// `provider`, its texts with `painter`.
    pub(super) fn events(
        &mut self,
        painter: &egui::Painter,
        (provider, kept): (Option<&mut dyn crate::surface::SurfaceProvider>, &Kept),
        p: Placed<'_>,
        pace: Pace,
    ) {
        let theme = self.reads.theme;
        let orientation = self.reads.orientation;
        let mut calm = core::mem::take(&mut self.views.calm);
        self.with(p.id, |v| {
            let Some((lane, focus)) = v.events() else { return };
            let focus = calm_view(&mut calm, painter.ctx(), (p.id, p.rect, focus), (pace, theme));
            let surface = crate::surface::Surface {
                track: LaneTrack::of(eventfull_core::TrackId(0)),
                rect: p.rect,
                clip: p.clip.intersect(painter.clip_rect()),
                orientation,
                body: crate::surface::Body::Events(lane),
                layer: crate::surface::Layer::default(),
                focus,
                highlight: None,
                filter: None,
                kept,
            };
            if let Some(provider) = provider {
                provider.surface(theme, &surface);
            }
            crate::surface::paint_texts(&painter.with_clip_rect(surface.clip), theme, &surface);
        });
        self.views.calm = calm;
    }

    /// What the view lane at `p` holds at `at`, along `axis`.
    pub(super) fn hit(&mut self, p: Placed<'_>, axis: &TimeAxis, at: ViewAt) -> Option<ViewHit> {
        let cx = self.reads.cx((p, self.rows(p.id)), axis, Some(at));
        self.with(p.id, |v| v.hit(&cx, at)).flatten()
    }

    /// Every view's marks in the overview strip at `rect`, running `o`, while the window has a run.
    pub(super) fn overview(&mut self, painter: &egui::Painter, (rect, o): (Rect, Orientation)) {
        let (theme, Some(run)) = (self.reads.theme, self.reads.run) else {
            return;
        };
        if let Some(c) = &mut self.comments {
            c.overview(painter, theme, (rect, o), run);
        }
        for (_, v) in &mut self.views.list {
            v.overview(painter, theme, (rect, o), run);
        }
    }

    /// Notes where the view `id`'s head or body was drawn.
    pub(super) fn record(&mut self, id: &str, head: Option<Rect>, body: Option<Rect>) {
        let shown = &mut self.views.shown;
        let at = if let Some(i) = shown.iter().position(|(i, ..)| i == id) {
            i
        } else {
            shown.push((id.to_owned(), Rect::NOTHING, Rect::NOTHING));
            shown.len() - 1
        };
        if let Some(e) = shown.get_mut(at) {
            e.1 = head.unwrap_or(e.1);
            e.2 = body.unwrap_or(e.2);
        }
    }
}

/// The pointer on the view lane at `rect`, while it is over `shown`, the part of it on screen: along and across from
/// its start, and the time there on `view`'s clock along `axis`.
pub(super) fn view_at(ui: &Ui, view: &ViewState, (shown, o, axis): (Rect, Orientation, &TimeAxis), rect: Rect) -> Option<ViewAt> {
    let p = crate::window::hover_pos(ui).filter(|p| shown.contains(*p))?;
    let (along, across) = match o {
        Orientation::Horizontal => (p.x - rect.left(), p.y - rect.top()),
        Orientation::Vertical => (p.y - rect.top(), p.x - rect.left()),
    };
    Some(at_along(view, axis, (along, across)))
}

/// The point `along`, `across` on a view lane, its time on `view`'s clock along `axis`.
pub(super) fn at_along(view: &ViewState, axis: &TimeAxis, (along, across): (f32, f32)) -> ViewAt {
    let s = axis.offset_at(f64::from(along));
    let tick = view.window().tick_at(view.clock(), s, Rounding::NearestEven).ok();
    ViewAt { along, across, tick }
}

impl super::Timeline {
    /// Shows `view` as a view lane under `id` from the next frame on (TL-202), in place of the view registered there;
    /// none removes it. The layout names the lane by `id` ([ViewDef](eventfull_view::ViewDef)): keep it across versions.
    /// [COMMENTS_VIEW] is the comment lane's while comments are on ([Self::set_comments]).
    pub fn set_view(&mut self, id: &str, view: Option<Box<dyn LaneView>>) {
        self.views.set(id, view);
    }

    /// The view registered under `id`.
    pub fn view_mut(&mut self, id: &str) -> Option<&mut (dyn LaneView + 'static)> {
        self.views.get_mut(id)
    }

    /// Where the body of the view lane `id` was on screen last frame, if it was drawn.
    pub fn view_lane_rect(&self, id: &str) -> Option<Rect> {
        self.views.shown.iter().find(|(i, ..)| i == id).map(|(.., b)| *b).filter(|r| r.is_positive())
    }

    /// Where the head of the view lane `id` was on screen last frame, if it was drawn.
    pub fn view_head_rect(&self, id: &str) -> Option<Rect> {
        self.views.shown.iter().find(|(i, ..)| i == id).map(|(_, h, _)| *h).filter(|r| r.is_positive())
    }

    /// Runs the view lane's own menu entry `chosen`, if one was, on it: the comment lane's while comments are on, else
    /// the host's.
    pub(super) fn view_act(&mut self, chosen: Option<super::heads::ViewActionChosen>, view: &mut ViewState) {
        let Some(chosen) = chosen else { return };
        if chosen.view == COMMENTS_VIEW
            && let Some(c) = self.comments.as_mut()
        {
            CommentLane { c, names: None, can_post: true }.act(&chosen.action, view);
        } else if let Some(v) = self.views.get_mut(&chosen.view) {
            v.act(&chosen.action, view);
        }
    }

    /// Measures the views among the lanes before they are arranged, in `theme` with time running `o`.
    pub(super) fn measure_views(&mut self, layout: &LayoutOwned, (theme, o): (&Theme, Orientation)) {
        let comments = self.comments.is_some();
        let ids = self.views.ids(comments);
        self.views.shown.clear();
        let can_post = self.editing.is_some() || self.comment_writer.is_some();
        let mut pass = Pass {
            views: &mut self.views,
            comments: comment_lane(self.comments.as_mut(), self.editing.as_ref().map(|e| &e.names), can_post),
            reads: Reads {
                store: &self.store,
                tracks: &self.shown.tracks,
                theme,
                orientation: o,
                bodies: &[],
                lanes_area: Rect::NOTHING,
                run: None,
            },
        };
        pass.measure(&ids, layout);
    }

    /// What the view lane under the pointer `hit` holds, with its id: none over any other lane, or over a view that takes
    /// the pointer itself.
    pub(super) fn view_hit(
        &mut self,
        (origin, a, axis): (egui::Pos2, &eventfull_view::arrange::Arrangement, &TimeAxis),
        (theme, view): (&Theme, &ViewState),
        hit: &eventfull_view::arrange::Hit,
    ) -> Option<(String, ViewHit)> {
        let eventfull_view::arrange::Hit::Lane { slot, along, across } = *hit else {
            return None;
        };
        let slot = a.slots.get(slot)?;
        let id = slot.view()?;
        if self.views.measured(id).is_none_or(|m| m.takes_pointer) {
            return None;
        }
        let placed = Placed {
            id,
            rect: crate::window::rect(origin, slot.body),
            clip: crate::window::rect(origin, a.clip_of(slot)),
        };
        let at = at_along(view, axis, (along, across));
        let lanes_area = crate::window::rect(origin, a.lanes_area());
        let o = a.orientation;
        let mut pass = Pass {
            views: &mut self.views,
            comments: None,
            reads: Reads {
                store: &self.store,
                tracks: &self.shown.tracks,
                theme,
                orientation: o,
                bodies: &self.bodies,
                lanes_area,
                run: None,
            },
        };
        pass.hit(placed, axis, at).map(|h| (id.to_owned(), h))
    }

    /// A click on the view lane `id` that hit `h`, or nothing of it: its items selected (Ctrl toggles them), else its
    /// span over the view's sources (Shift stretches the range to it); a click on nothing clears the selection. The
    /// cursor went where the layout's snap put it, as on a track lane.
    pub(super) fn view_click(&self, ui: &Ui, view: &mut ViewState, (id, h): (&str, Option<&ViewHit>)) {
        let mods = ui.input(|i| i.modifiers);
        let sources = self.views.measured(id).map_or(&[][..], |m| m.sources.as_slice());
        let current = view.selection();
        let next = match h {
            Some(h) if !h.items.is_empty() && mods.command => h.items.iter().fold(current.clone(), |s, i| s.toggled(*i)),
            Some(h) if !h.items.is_empty() => eventfull_view::Selection::new(h.items.iter().copied(), None),
            Some(ViewHit { span: Some(span), .. }) => match (mods.shift, sources.is_empty()) {
                (true, true) => current.with_range(current.range().map_or(*span, |r| r.hull(*span))),
                (true, false) => {
                    current.extended_to(span.end(), span.start(), sources.iter().map(|l| self.shown.tracks.track_of(*l).track))
                }
                (false, true) => eventfull_view::Selection::range_only(*span),
                (false, false) => eventfull_view::Selection::range_on(*span, sources.iter().map(|l| self.shown.tracks.track_of(*l).track)),
            },
            _ if mods.shift || mods.command => return,
            _ => eventfull_view::Selection::default(),
        };
        if *view.selection() != next {
            view.select(next);
        }
    }
}
