//! Which timeline is active (TL-316): the one that takes the keys, a 3D mouse and a host's one transport while several
//! are shown.
//!
//! It is the one last pressed, scrolled over or given keyboard focus, or the one a host [set]s. Each OS window has one:
//! with a single timeline there it is that one, and when the active one closes or is hidden, the one last active before
//! it. Only the timelines of the window with the focus [take keys](takes_keys). The wheel and drags stay with the
//! timeline under the pointer.
//!
//! The rule reads the frame's input before the first timeline of a pass takes a key, against where each was drawn last,
//! so the order they are drawn in never decides.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use egui::{Context, Event, Id, LayerId, Pos2, Rect, Ui, ViewportId};
use eventfull_view::ViewContext;

/// The timelines not shown now whose turn is kept, for when they show again.
const HIDDEN_KEPT_MAX: usize = 64;

/// One timeline's name among those of an egui context.
///
/// A host that makes a timeline's widget anew, as for another project in the same tile, gives the new one the same name
/// ([Timeline::set_id](crate::widget::Timeline::set_id)), so it stays active.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TimelineId(u64);

impl TimelineId {
    /// A name no other timeline of the process has.
    pub fn new() -> Self {
        // one counter for the process: names must differ over every egui context a timeline may move between
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }

    /// The name as a number, for marks.
    pub(crate) const fn number(self) -> u64 {
        self.0
    }

    /// The egui id of `what` in this timeline: another's in the same window has another.
    pub(crate) fn key(self, what: &'static str) -> Id {
        Id::unique(("eventfull-timeline", self.0, what))
    }
}

impl Default for TimelineId {
    fn default() -> Self {
        Self::new()
    }
}

/// How one timeline stands this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Standing {
    /// Whether it takes this frame's keys.
    pub(crate) keys: bool,
    /// Whether it is the active one of those over its view context.
    pub(crate) leads: bool,
    /// Whether it makes its view the one that leads: it became the active one of those, or its window has the focus. A
    /// timeline in a window with a context of its own is not known here, so one that stays active leaves the lead with
    /// whoever took it since (TL-362).
    pub(crate) takes_lead: bool,
    /// Whether it is the active one of its window.
    pub(crate) active: bool,
    /// Whether its window shows more than one.
    pub(crate) several: bool,
    /// Whether others over its view context are shown.
    pub(crate) peers: bool,
}

/// A timeline as it was last drawn.
#[derive(Debug, Clone)]
struct Drawn {
    id: TimelineId,
    viewport: ViewportId,
    /// The pass of its viewport it was drawn in.
    pass: u64,
    /// What of it shows on screen, and the layer it is on.
    rect: Rect,
    layer: LayerId,
    /// The context its view is linked to.
    context: Option<ViewContext>,
    /// Whether it was the active one of those over its view context.
    leads: bool,
}

impl Drawn {
    /// Whether it led over `context` in the pass before `now`'s, or already in it.
    fn led(&self, now: &Now, context: Option<&ViewContext>) -> bool {
        let same = match (&self.context, context) {
            (Some(a), Some(b)) => a.same(b),
            (None, None) => true,
            _ => false,
        };
        self.leads && same && now.shows(self)
    }
}

/// The timelines of an egui context, the last active one last.
#[derive(Debug, Default)]
struct Timelines {
    order: Vec<Drawn>,
    /// The viewport and the pass whose input was read last.
    read: Option<(ViewportId, u64)>,
    /// The window that had the focus last, and the widget that had the keyboard there.
    focus: Option<(ViewportId, Option<Id>)>,
}

impl Timelines {
    /// Makes the timeline `id` the last active one.
    fn touch(&mut self, id: TimelineId) {
        if let Some(at) = self.order.iter().position(|d| d.id == id) {
            let d = self.order.remove(at);
            self.order.push(d);
        }
    }

    /// The timelines `now` shows, the last active first.
    fn shown<'a>(&'a self, now: &'a Now) -> impl Iterator<Item = &'a Drawn> {
        self.order.iter().rev().filter(|d| now.shows(d))
    }

    /// The active timeline of `viewport`.
    fn active_in(&self, now: &Now, viewport: ViewportId) -> Option<TimelineId> {
        self.shown(now).find(|d| d.viewport == viewport).map(|d| d.id)
    }

    /// Takes in the input of `now`'s pass, once: a window that got the focus brings its active timeline forward, then
    /// each press, scroll and move of the keyboard focus the timeline it was on.
    fn read(&mut self, ctx: &Context, now: &Now) {
        if self.read == Some((now.viewport, now.pass)) {
            return;
        }
        self.read = Some((now.viewport, now.pass));
        if !now.focused {
            return;
        }
        let keyboard = ctx.memory(egui::Memory::focused);
        let before = self.focus.replace((now.viewport, keyboard));
        if before.is_none_or(|(v, _)| v != now.viewport)
            && let Some(id) = self.active_in(now, now.viewport)
        {
            self.touch(id);
        }
        if before != Some((now.viewport, keyboard))
            && let Some(r) = keyboard.and_then(|id| ctx.read_response(id))
            && let Some(id) = self.at(now, r.rect.center(), r.layer_id)
        {
            self.touch(id);
        }
        for p in pointed(ctx) {
            if let Some(id) = ctx.layer_id_at(p).and_then(|layer| self.at(now, p, layer)) {
                self.touch(id);
            }
        }
    }

    /// The timeline of `now`'s window drawn at `p` on `layer`.
    fn at(&self, now: &Now, p: Pos2, layer: LayerId) -> Option<TimelineId> {
        self.shown(now)
            .find(|d| d.viewport == now.viewport && d.layer == layer && d.rect.contains(p))
            .map(|d| d.id)
    }

    /// Lets go of the longest unused timelines that no window shows, past [HIDDEN_KEPT_MAX].
    fn prune(&mut self, now: &Now) {
        let hidden = self.order.iter().filter(|d| !now.shows(d)).count();
        let mut over = hidden.saturating_sub(HIDDEN_KEPT_MAX);
        self.order.retain(|d| {
            let drop = over > 0 && !now.shows(d);
            over -= usize::from(drop);
            !drop
        });
    }
}

/// The pass asking, and the last pass of every window open.
struct Now {
    viewport: ViewportId,
    pass: u64,
    focused: bool,
    windows: Vec<(ViewportId, u64)>,
}

impl Now {
    fn of(ctx: &Context) -> Self {
        let viewport = ctx.viewport_id();
        let (focused, ids) = ctx.input(|i| (i.focused, i.raw.viewports.keys().copied().collect::<Vec<_>>()));
        let windows = ids.into_iter().map(|v| (v, ctx.cumulative_pass_nr_for(v))).collect();
        Self { viewport, pass: ctx.cumulative_pass_nr(), focused, windows }
    }

    /// Whether `d` shows: its window is open and drew it in its last pass, or has yet to in this one.
    fn shows(&self, d: &Drawn) -> bool {
        if d.viewport == self.viewport {
            return d.pass + 1 >= self.pass;
        }
        // a window idle since draws nothing and counts no pass
        self.windows.iter().any(|(v, pass)| *v == d.viewport && d.pass + 1 >= *pass)
    }
}

/// Where this frame's presses and scrolls were.
fn pointed(ctx: &Context) -> Vec<Pos2> {
    ctx.input(|i| {
        let over = i.pointer.latest_pos();
        i.events
            .iter()
            .filter_map(|e| match e {
                Event::PointerButton { pos, pressed: true, .. } => Some(*pos),
                Event::MouseWheel { .. } | Event::Zoom(_) => over,
                _ => None,
            })
            .collect()
    })
}

/// Runs `f` on the timelines of `ctx` with the pass's input read; `f` must not call `ctx`.
fn with<R>(ctx: &Context, f: impl FnOnce(&mut Timelines, &Now) -> R) -> R {
    let state = ctx.data_mut(|d| d.get_temp_mut_or_default::<Arc<Mutex<Timelines>>>(Id::unique("eventfull-active-timeline")).clone());
    let now = Now::of(ctx);
    let mut t = state.lock().unwrap_or_else(PoisonError::into_inner);
    t.read(ctx, &now);
    f(&mut t, &now)
}

/// Says the timeline `id` is drawn in `rect` of `ui` this pass, its view linked to `context`: how it stands.
pub(crate) fn draw(ui: &Ui, id: TimelineId, rect: Rect, context: Option<&ViewContext>) -> Standing {
    let (rect, layer) = (rect.intersect(ui.clip_rect()), ui.layer_id());
    let nobody_leads = context.is_some_and(|c| c.lead().is_none());
    with(ui.ctx(), |t, now| {
        let drawn = Drawn {
            id,
            viewport: now.viewport,
            pass: now.pass,
            rect,
            layer,
            context: context.cloned(),
            leads: false,
        };
        let led = t.order.iter().any(|d| d.id == id && d.led(now, context));
        match t.order.iter_mut().find(|d| d.id == id) {
            Some(d) => *d = drawn,
            // one shown for the first time is behind those already there until it is used
            None => t.order.insert(0, drawn),
        }
        t.prune(now);
        let active = t.active_in(now, now.viewport) == Some(id);
        let same = |d: &&Drawn| match (&d.context, context) {
            (Some(a), Some(b)) => a.same(b),
            _ => d.id == id,
        };
        let leads = t.shown(now).find(&same).is_some_and(|d| d.id == id);
        let peers = t.shown(now).filter(same).nth(1).is_some();
        if let Some(d) = t.order.iter_mut().find(|d| d.id == id) {
            d.leads = leads;
        }
        Standing {
            keys: active && now.focused,
            leads,
            takes_lead: leads && (now.focused || !led || nobody_leads),
            active,
            peers,
            several: t.shown(now).filter(|d| d.viewport == now.viewport).nth(1).is_some(),
        }
    })
}

/// The active timeline of the window `ctx` draws now; none while it shows none.
pub fn active(ctx: &Context) -> Option<TimelineId> {
    with(ctx, |t, now| t.active_in(now, now.viewport))
}

/// The timeline last active in any open window: what a window without one drives.
pub fn last_active(ctx: &Context) -> Option<TimelineId> {
    with(ctx, |t, now| t.shown(now).next().map(|d| d.id))
}

/// Whether the timeline `id` takes the keys of the window `ctx` draws now, and a 3D mouse: it is the active one there,
/// and the window has the focus.
pub fn takes_keys(ctx: &Context, id: TimelineId) -> bool {
    with(ctx, |t, now| now.focused && t.active_in(now, now.viewport) == Some(id))
}

/// Makes the timeline `id` the active one of its window, as a host does for the tile it gives the focus. Nothing for
/// one never drawn.
pub fn set(ctx: &Context, id: TimelineId) {
    with(ctx, |t, _| t.touch(id));
    ctx.request_repaint();
}
