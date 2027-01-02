//! What a keep rule does to the lanes (TL-395): a thin bar over each stretch kept past the window, a fine line where the
//! window ends on a track being recorded, the sign of the rule on the lane's head, and what a person keeps and lets go.
//!
//! | Input | Does |
//! |---|---|
//! | The pointer on a bar | says who asked for the stretch, for which item and why |
//! | A click on a bar | goes to that item, or to the stretch where it is for none |
//! | A right click on a bar | opens its menu: go to its item, let it go |
//! | The pointer on the window's edge, near the lane's edge or off its items | says what goes next |
//! | A click on the sign | opens its menu: keep what just happened |
//! | Shift+K (`keep.just_happened`) | keeps what the window of every rule holds now |
//!
//! A track without a rule and without kept stretches gets none of it. An overlay lane shows what its own track keeps, not
//! that of the tracks laid over it, and a lane that shows another run for a while shows none.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use egui::{CursorIcon, Painter, Popup, Rect, Role, Sense, SetOpenCommand, Stroke, Ui, WidgetInfo};
use eventfull_core::{Actor, FactRef, ItemRef, KEPT_SPANS_MAX, KeepRule, KeptSpan, RunId};
use eventfull_store::{KeepNow, KeptSpanOf, LaneTrack, LayerPlace, Store, TrackFacts};
use eventfull_time::{Clock, ClockKey, FloatSecs, Tick, TickSpan};
use eventfull_view::arrange::{Arrangement, Hit};
use eventfull_view::keep::{KeepLive, KeepSign, KeptSpans, KeptUnder, window_edge};
use eventfull_view::unrecorded::along;
use eventfull_view::{KeepAct, Orientation, Selection, TimeAxis, ViewState};

use super::hover::{repaint_after, secs};
use super::list::{OwnClock, Request};
use super::shape::built_in_entry;
use super::{EditEvent, Timeline};
use crate::frame::{Frame, PixelGrid};
use crate::head::KeepMark;
use crate::lane::routes::Routes;
use crate::theme::Theme;

/// How thick a bar is, across the lane, in points.
const BAR_PX: f32 = 3.0;
/// How far from the lane's near edge the pointer is on a bar, in points.
const BAR_REACH_PX: f32 = 5.0;
/// How near the pointer is to the window's edge to mean it, in points.
const EDGE_REACH_PX: f64 = 3.0;
/// The least time between two reads of a lane's rule and stretches while a run is being written.
const READ_EVERY: Duration = Duration::from_millis(250);

const READ_ONLY: &str = "The project is open to read only.";
const NO_RULE: &str = "No track being recorded has a keep rule.";
const NOT_COVERED: &str = "None of the selected tracks is being recorded under a keep rule.";
const NO_RANGE: &str = "Only items are selected: select a range or draw a shape for its times.";
const NO_MAP: &str = "No clock map leads from the view's time to that of the tracks.";
const NOTHING_YET: &str = "Nothing is recorded yet.";
const GONE: &str = "The rule let go of it already.";
const NO_ITEM: &str = "It is kept for no item.";

/// What the entries that keep by hand are named, as a screen reader and a test read them.
pub mod keep_labels {
    /// Keeps the selected stretch of the tracks with a keep rule, in the selection's menu.
    pub const KEEP_SELECTION: &str = "Keep it";
    /// Keeps what the window of every rule holds now, in the selection's menu and that of a head's sign.
    pub const JUST_HAPPENED: &str = "Keep what just happened";
    /// Goes to the item a stretch is kept for, in the menu of its bar.
    pub const GO_TO_ITEM: &str = "Go to its item";
    /// Lets a kept stretch go, in the menu of its bar.
    pub const LET_GO: &str = "Let it go";
}

/// The keep rules and the kept stretches of the lanes in view.
#[derive(Default)]
pub(super) struct Keeps {
    lanes: Vec<LaneKeep>,
    /// From the tracks' clocks to those their lanes count.
    routes: Routes,
    /// An edit was made here: the next frame reads every lane again.
    edited: bool,
    /// The stretch whose menu is open.
    menu: Option<(LaneTrack, KeptUnder)>,
    /// Who keeps by hand, as the host named them.
    actor: Option<Actor>,
}

/// What a lane was read for: another needs another read at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ReadFor {
    run: RunId,
    /// The clock the lane is drawn on.
    clock: ClockKey,
}

/// One lane's.
struct LaneKeep {
    lane: LaneTrack,
    /// None before the first read.
    read_for: Option<ReadFor>,
    /// The changes of the store it was read at, and when by egui's clock.
    changes: u64,
    read_at: FloatSecs,
    /// Of a run being written, as [Self::now] to [Self::gone_to] are.
    rule: Option<KeepRule>,
    now: Option<KeepNow>,
    /// The track's clock.
    clock: Option<Clock>,
    /// How far the track is recorded and where the newest stretch ends that went, on its clock.
    recorded: Option<Tick>,
    gone_to: Option<Tick>,
    /// The stretches the rule keeps now.
    stretches: usize,
    /// Kept data went, or was not kept, for want of room.
    is_full: bool,
    sign: Option<KeepSign>,
    /// On the clock the lane is drawn on.
    spans: KeptSpans,
    /// The bars, in points along the lane.
    bars: Vec<(f64, f64)>,
    /// The edge of the window on that clock, and along the lane; none where it is not in view.
    edge: Option<(Tick, f64)>,
}

/// What of a keep rule is under the pointer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum KeepUnder {
    /// The bar of a kept stretch.
    Kept(LaneTrack, KeptUnder),
    /// The edge of the window, at a tick of the clock its lane is drawn on.
    Edge(LaneTrack, Tick),
}

impl LaneKeep {
    fn new(lane: LaneTrack) -> Self {
        Self {
            lane,
            read_for: None,
            changes: 0,
            read_at: FloatSecs::of(f64::NEG_INFINITY),
            rule: None,
            now: None,
            clock: None,
            recorded: None,
            gone_to: None,
            stretches: 0,
            is_full: false,
            sign: None,
            spans: KeptSpans::default(),
            bars: Vec::new(),
            edge: None,
        }
    }

    /// What its head tells; none without a rule in force.
    fn live(&self) -> Option<KeepLive<'_>> {
        Some(KeepLive {
            rule: self.rule.as_ref()?,
            now: self.now.as_ref(),
            stretches: self.stretches,
            is_full: self.is_full,
            live: self.recorded.zip(self.clock.as_ref()),
        })
    }

    /// Reads the rule and the kept stretches of the track of `facts` from the store of `t`, for a lane drawn on clock `to`.
    fn read(&mut self, t: &Timeline, facts: &TrackFacts, (routes, to): (&mut Routes, ClockKey)) {
        let at = (facts.run, facts.id);
        let read_for = ReadFor { run: facts.run, clock: to };
        if self.read_for.replace(read_for).is_none_or(|was| was.run != facts.run) {
            self.recorded = None;
        }
        let graph = t.shown.tracks.clock_graph();
        // without a map to the lane's clock there is no place for them
        let on_lane = routes.get(graph, facts.run, facts.clock, to);
        let on_lane = on_lane.map(|map| map.map(|m| LayerPlace::new(Arc::clone(m))));
        let mut spans: Vec<KeptSpanOf> = Vec::new();
        if let Ok(on_lane) = &on_lane {
            t.list_layout.each_run(facts, &mut |run, place| {
                let placed = |tick: Tick| {
                    let on_track = place.map_or(tick.0, |p| p.bound(tick.0));
                    Tick(on_lane.as_ref().map_or(on_track, |p| p.bound(on_track)))
                };
                let kept = t.store.kept_spans((run, facts.id)).into_iter();
                spans.extend(kept.filter_map(|k| {
                    let span = TickSpan::new(placed(k.span.start()), placed(k.span.end()))?;
                    Some(KeptSpanOf { of: k.of, span })
                }));
            });
        }
        // a run that shows in several stretches of its lane was read for each
        spans.sort_by_key(|k| (k.of, k.span.start(), k.span.end()));
        spans.dedup();
        let mut last = None;
        self.stretches = spans.iter().filter(|k| k.of.run == facts.run && last.replace(k.of) != Some(k.of)).count();
        self.spans.fill(spans);
        self.rule = if facts.live { t.store.keep_rule(at) } else { None };
        if self.rule.is_none() {
            (self.now, self.clock, self.gone_to, self.sign) = (None, None, None, None);
            return;
        }
        self.now = t.store.keep_now(at);
        self.clock = clock_of(t, facts);
        self.recorded = self.recorded.max(recorded_to(&t.store, facts));
        self.gone_to = t.store.rule_gone_to(at);
        self.is_full = t.store.is_kept_full(at);
        self.sign = self.live().map(|live| KeepSign::new(&live));
    }

    /// Lays its bars and the edge of its window out along `axis`, the view's.
    fn place(&mut self, t: &Timeline, facts: &TrackFacts, (routes, axis): (&mut Routes, &TimeAxis)) {
        self.edge = None;
        self.bars.clear();
        if self.spans.is_empty() && self.rule.is_none() {
            return;
        }
        let own = t.shown.own_clock(&t.request, self.lane);
        let edge = self.edge_tick(t, facts, routes);
        let Self { spans, bars, .. } = self;
        let edge = on_axis((&t.request, own), axis, |along| {
            spans.bars(along, axis.len_px(), bars);
            edge.map(|tick| (tick, along(tick)))
        });
        let marks = t.shown.unrecorded.get(&self.lane).map_or(&[][..], Vec::as_slice);
        // before the first data of the track nothing waits to go
        let recorded = |at: f64| !marks.iter().any(|m| (m.along.0..=m.along.1).contains(&at));
        let in_view = |at: f64| at > 0.0 && at < axis.len_px();
        self.edge = edge.flatten().filter(|(_, at)| in_view(*at) && recorded(*at));
    }

    /// The edge of the window on the clock the lane is drawn on, as of this frame; none while nothing is old enough to go.
    fn edge_tick(&self, t: &Timeline, facts: &TrackFacts, routes: &mut Routes) -> Option<Tick> {
        let (rule, clock) = (self.rule.as_ref()?, self.clock.as_ref()?);
        let said = t.request.edges.iter().find(|e| e.is_of((facts.run, facts.id), facts.clock)).map(|e| e.at);
        let edge = window_edge(&rule.window, clock, said.max(self.recorded), self.gone_to)?;
        let to = self.read_for?.clock;
        let edge = match routes.get(t.shown.tracks.clock_graph(), facts.run, facts.clock, to).ok()? {
            Some(map) => Tick(LayerPlace::new(Arc::clone(map)).bound(edge.0)),
            None => edge,
        };
        let is_main = to == t.request.clock.key();
        let from = t.tape().filter(|_| is_main).map(|tape| tape.from);
        Some(edge).filter(|e| from.is_none_or(|from| *e > from))
    }
}

/// What `f` makes of where a tick of a lane lies along `axis`, the view's: on the lane's own clock `own`, else on that of `r`.
/// None where the axis does not reach.
fn on_axis<R>((r, own): (&Request, Option<&OwnClock>), axis: &TimeAxis, f: impl FnOnce(&dyn Fn(Tick) -> f64) -> R) -> Option<R> {
    let own_axis;
    let (axis, clock) = match own {
        Some(own) => {
            own_axis = own.axis(axis)?;
            (&own_axis, &own.clock)
        }
        None => (axis, &r.clock),
    };
    let aff = axis.anchor().same_clock(clock)?;
    Some(f(&|tick| along(axis, &aff, tick)))
}

/// The clock the track of `facts` counts.
fn clock_of(t: &Timeline, facts: &TrackFacts) -> Option<Clock> {
    let described = t.store.described(facts.run).ok()?;
    Some(t.shown.tracks.clock_of(facts, &described)?.into_owned())
}

/// How far the track of `facts` is recorded, on its clock: what its writer said, else its newest item.
fn recorded_to(store: &Store, facts: &TrackFacts) -> Option<Tick> {
    let newest = store.newest_start(facts.run, facts.id).ok().flatten();
    store.covered_of(facts.run, facts.id, facts.clock).max(newest)
}

impl Keeps {
    fn of(&self, lane: LaneTrack) -> Option<&LaneKeep> {
        self.lanes.iter().find(|l| l.lane == lane)
    }

    /// The sign on the head of `lane`; none without a rule in force.
    pub(super) fn sign(&self, lane: LaneTrack) -> Option<&KeepSign> {
        self.of(lane)?.sign.as_ref()
    }

    /// How the head of `lane` draws its sign.
    pub(super) fn mark(&self, lane: LaneTrack) -> Option<KeepMark> {
        let sign = self.sign(lane)?;
        Some(if sign.warning.is_some() {
            KeepMark::Warning
        } else {
            KeepMark::Quiet
        })
    }

    /// What the card of the sign of `lane` tells.
    pub(super) fn live(&self, lane: LaneTrack) -> Option<KeepLive<'_>> {
        self.of(lane)?.live()
    }

    /// Paints the bars of `lane` and the edge of its window over its body `rect`, time running `o`.
    pub(super) fn paint(&self, painter: &Painter, theme: &Theme, lane: LaneTrack, (rect, o): (Rect, Orientation)) {
        let Some(keep) = self.of(lane).filter(|k| k.edge.is_some() || !k.bars.is_empty()) else {
            return;
        };
        let painter = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
        let f = Frame { rect, o, k: 1.0, pixels: PixelGrid::POINTS };
        if let Some((_, at)) = keep.edge {
            let stroke = Stroke::new(theme.sizes.hairline_px, theme.colors.ink3);
            painter.line_segment([f.sharp(at, 0.0), f.sharp(at, f.thick())], stroke);
        }
        for (from, to) in &keep.bars {
            painter.rect_filled(f.rect(*from, *to, 0.0, BAR_PX), 0.0, theme.colors.ink2);
        }
    }

    /// Reads and lays out the lanes of `a` in view.
    fn lay_out(&mut self, ctx: &egui::Context, t: &Timeline, (a, axis): (&Arrangement, &TimeAxis)) {
        let (now, changes) = (FloatSecs::of(ctx.input(|i| i.time)), t.list_layout.changes());
        let tracks = &t.shown.tracks;
        // a lane that shows another run for a while has neither its rule nor its stretches
        let is_itself = |lane: LaneTrack| lane.run.is_none() && !t.request.instead.iter().any(|(of, _)| *of == lane);
        let shown = || a.visible_slots().filter_map(|(_, s)| s.track()).filter(|lane| is_itself(*lane));
        self.lanes.retain(|l| tracks.stored(l.lane).is_some() && shown().any(|lane| lane == l.lane));
        let edited = core::mem::take(&mut self.edited);
        for lane in shown() {
            let Some(facts) = tracks.stored(lane) else { continue };
            let i = self.lanes.iter().position(|l| l.lane == lane).unwrap_or_else(|| {
                self.lanes.push(LaneKeep::new(lane));
                self.lanes.len() - 1
            });
            let Self { lanes, routes, .. } = self;
            let Some(keep) = lanes.get_mut(i) else { continue };
            let clock = t.shown.own_clock(&t.request, lane).map_or(&t.request.clock, |own| &own.clock).key();
            let at_once = edited || keep.read_for != Some(ReadFor { run: facts.run, clock });
            let (changed, left) = (keep.changes != changes, secs(READ_EVERY) - (now - keep.read_at));
            if at_once || ((changed || facts.live) && left.get() <= 0.0) {
                keep.read(t, facts, (routes, clock));
                (keep.changes, keep.read_at) = (changes, now);
            } else if changed && (keep.rule.is_some() || !keep.spans.is_empty()) {
                repaint_after(ctx, left);
            }
            keep.place(t, facts, (routes, axis));
        }
    }
}

/// A track being recorded under a keep rule.
struct Ruled<'a> {
    facts: &'a TrackFacts,
    rule: KeepRule,
}

impl Timeline {
    /// Reads what the keep rules of the lanes in view do and lays it out on `axis`.
    pub(super) fn lay_out_keeps(&mut self, ctx: &egui::Context, at: (&Arrangement, &TimeAxis)) {
        let mut keeps = core::mem::take(&mut self.keeps);
        keeps.lay_out(ctx, self, at);
        self.keeps = keeps;
    }

    /// What of a keep rule lies under `hit`: a bar over all else of its lane, the edge of the window at the lane's
    /// near edge and where no item is.
    pub(super) fn keep_under(&self, a: &Arrangement, axis: &TimeAxis, hit: &Hit) -> Option<KeepUnder> {
        let Hit::Lane { slot, along: at, across } = *hit else { return None };
        let lane = a.slots.get(slot)?.track()?;
        let keep = self.keeps.of(lane)?;
        let at = f64::from(at);
        if across <= BAR_REACH_PX && !keep.bars.is_empty() {
            let own = self.shown.own_clock(&self.request, lane);
            if let Some(kept) = on_axis((&self.request, own), axis, |along| keep.spans.under(along, at)).flatten() {
                return Some(KeepUnder::Kept(lane, kept));
            }
        }
        let (tick, _) = keep.edge.filter(|(_, edge)| (edge - at).abs() <= EDGE_REACH_PX)?;
        (across <= BAR_REACH_PX || self.under(a, hit).is_none()).then_some(KeepUnder::Edge(lane, tick))
    }

    /// A click on the bar of a kept stretch: goes to the item it is kept for, else to the stretch. Whether `hit` is on one.
    pub(super) fn kept_click(&mut self, view: &mut ViewState, (a, axis): (&Arrangement, &TimeAxis), hit: &Hit) -> bool {
        let Some(KeepUnder::Kept(lane, kept)) = self.keep_under(a, axis, hit) else {
            return false;
        };
        self.go_to_kept(view, a, (lane, kept));
        true
    }

    fn go_to_kept(&mut self, view: &mut ViewState, a: &Arrangement, (lane, kept): (LaneTrack, KeptUnder)) {
        let item = self.store.kept_stretch(kept.of).and_then(|k| k.item);
        if let Some((item, (of, span))) = item.and_then(|item| Some((item, self.item_place(&item, view)?))) {
            view.reveal(span).ok();
            view.select(Selection::item(item));
            self.bring_lane(of, a);
            return;
        }
        // kept for no item, or for one of a track the view does not show
        let span = match self.shown.own_clock(&self.request, lane) {
            Some(own) => own.on_view(&self.request, kept.span),
            None => Some(kept.span),
        };
        if let Some(span) = span {
            view.reveal(span).ok();
        }
    }

    /// The lane that shows `item`, and where it lies on the view's clock.
    fn item_place(&mut self, item: &ItemRef, view: &ViewState) -> Option<(LaneTrack, TickSpan)> {
        let Self { store, list_layout, request, shown, .. } = self;
        let (lane, ordinal) = list_layout.lane_of(store, (request, &shown.tracks), item)?;
        let own = shown.own_clock(request, lane);
        let clock = own.map_or(view.clock(), |own| &own.clock);
        let asked = (lane, ordinal..ordinal + 1, request.hover_digits());
        let read = list_layout.items(store, (request, &shown.tracks, clock), asked);
        let times = read.items.first()?;
        let span = TickSpan::new(Tick(times.start), Tick(times.end.max(times.start)))?;
        Some((lane, own.map_or(Some(span), |own| own.on_view(request, span))?))
    }

    /// The tracks being recorded under a keep rule, each once.
    fn ruled(&self) -> Vec<Ruled<'_>> {
        let mut out: Vec<Ruled<'_>> = Vec::new();
        for facts in self.shown.tracks.stored_tracks().filter(|f| f.live) {
            if out.iter().any(|r| (r.facts.run, r.facts.id) == (facts.run, facts.id)) {
                continue;
            }
            if let Some(rule) = self.store.keep_rule((facts.run, facts.id)) {
                out.push(Ruled { facts, rule });
            }
        }
        out
    }

    /// Why [Self::keep_what_happened] keeps nothing now; none where it does.
    pub(super) fn just_happened_off(&self) -> Option<&'static str> {
        if self.store.is_read_only() {
            return Some(READ_ONLY);
        }
        self.ruled().is_empty().then_some(NO_RULE)
    }

    /// Why [Self::keep_selection] keeps nothing now; none where it does.
    pub(super) fn keep_selection_off(&self, selection: &Selection) -> Option<&'static str> {
        if self.store.is_read_only() {
            return Some(READ_ONLY);
        }
        if selection.range().is_none() {
            return Some(NO_RANGE);
        }
        let ruled = self.ruled();
        if ruled.is_empty() {
            return Some(NO_RULE);
        }
        (!ruled.iter().any(|r| selection.covers(r.facts.id))).then_some(NOT_COVERED)
    }

    /// Keeps the selected stretch of `view`, by hand, of each track it covers that is being recorded under a keep rule
    /// (TL-395): past the rule's window, until it is let go or its undo. It may reach past what is recorded.
    ///
    /// Of the tracks of one run it is one kept stretch, which one undo lets go. Refused, with why, where nothing of it can be
    /// kept: no range, no such track, or all of it gone already.
    pub fn keep_selection(&mut self, view: &ViewState) -> EditEvent {
        let selection = view.selection();
        if let Some(off) = self.keep_selection_off(selection) {
            return EditEvent::Refused(off.to_owned());
        }
        let Some(range) = selection.range() else {
            return EditEvent::Refused(NO_RANGE.to_owned());
        };
        let from = view.clock().key();
        let mut spans = Vec::new();
        for r in self.ruled().iter().filter(|r| selection.covers(r.facts.id)) {
            let on_track = |tick| self.on_clock((r.facts.run, from, tick), r.facts.clock);
            // a range of one instant keeps the items that start there
            let span = on_track(range.start())
                .zip(on_track(range.end()))
                .and_then(|(a, b)| TickSpan::new(a, b.max(Tick(a.0.saturating_add(1)))));
            spans.extend(span.map(|span| (r.facts.run, KeptSpan { track: r.facts.id, span })));
        }
        self.keep_spans(spans, NO_MAP)
    }

    /// Keeps what the window of every keep rule holds now, by hand: of each track being recorded under one, from the edge of
    /// its window to its newest data (TL-395).
    ///
    /// Of the tracks of one run it is one kept stretch, which one undo lets go. Refused, with why, where there is nothing to
    /// keep.
    pub fn keep_what_happened(&mut self) -> EditEvent {
        if let Some(off) = self.just_happened_off() {
            return EditEvent::Refused(off.to_owned());
        }
        let mut spans = Vec::new();
        for Ruled { facts, rule } in self.ruled() {
            let Some(to) = recorded_to(&self.store, facts) else { continue };
            let gone_to = self.store.rule_gone_to((facts.run, facts.id));
            let edge = clock_of(self, facts).and_then(|clock| window_edge(&rule.window, &clock, Some(to), gone_to));
            // a window of bytes alone that nothing left yet holds all there is
            let span = TickSpan::new(edge.unwrap_or(Tick(i64::MIN)), Tick(to.0.saturating_add(1)));
            spans.extend(span.map(|span| (facts.run, KeptSpan { track: facts.id, span })));
        }
        self.keep_spans(spans, NOTHING_YET)
    }

    /// Lets the kept stretch `of` go (TL-395): its data then goes as any other past the window. An undo of the entry within
    /// that time loses nothing.
    pub fn let_kept_go(&mut self, of: FactRef) -> EditEvent {
        self.keeps.edited = true;
        match self.store.hold_kept(self.keeps_as(), of, false) {
            Ok(entry) => EditEvent::Made(entry),
            Err(e) => EditEvent::Refused(e.to_string()),
        }
    }

    /// Names who keeps by hand and lets go here (TL-395), with an editor or without one: their undo then takes it back, and
    /// no other edit of theirs. With None it is the editor's actor ([Self::set_editor]), else the store's own.
    pub fn set_keep_actor(&mut self, actor: Option<Actor>) {
        self.keeps.actor = actor;
    }

    fn keeps_as(&self) -> Option<Actor> {
        self.keeps.actor.or_else(|| self.editing.as_ref().map(|e| e.editor.actor()))
    }

    /// Keeps `spans`, those of one run as one stretch; refused for `none` where there is none. Of several runs the event names
    /// the last entry.
    fn keep_spans(&mut self, spans: Vec<(RunId, KeptSpan)>, none: &str) -> EditEvent {
        if spans.is_empty() {
            return EditEvent::Refused(none.to_owned());
        }
        let mut of_runs: BTreeMap<RunId, Vec<KeptSpan>> = BTreeMap::new();
        for (run, span) in spans {
            of_runs.entry(run).or_default().push(span);
        }
        self.keeps.edited = true;
        let actor = self.keeps_as();
        let mut made = None;
        for (run, spans) in &of_runs {
            for spans in spans.chunks(KEPT_SPANS_MAX) {
                match self.store.keep_by_hand(actor, *run, spans) {
                    Ok(entry) => made = entry.or(made),
                    Err(e) => return EditEvent::Refused(e.to_string()),
                }
            }
        }
        made.map_or_else(|| EditEvent::Refused(GONE.to_owned()), EditEvent::Made)
    }

    /// Does what commands and this frame's keys asked to keep by hand. Asked before the transport, whose K egui matches with
    /// Shift held too.
    pub(super) fn keep_keys(&mut self, ui: &Ui, view: &mut ViewState) -> Option<EditEvent> {
        let mut acts = view.take_keep_acts();
        // a frame without a key looks no chord up
        let any_key = ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key { pressed: true, .. })));
        if any_key && self.standing.keys && !ui.ctx().egui_wants_keyboard_input() {
            let keys = [
                ("keep.selection", KeepAct::Selection),
                ("keep.just_happened", KeepAct::JustHappened),
            ];
            acts.extend(keys.into_iter().filter(|(id, _)| crate::input::pressed(ui, id)).map(|(_, act)| act));
        }
        let mut edit = None;
        for act in acts {
            edit = Some(match act {
                KeepAct::Selection => self.keep_selection(view),
                KeepAct::JustHappened => self.keep_what_happened(),
            });
            ui.ctx().request_repaint();
        }
        edit
    }

    /// The signs on the heads and their menu, and the menu of the bar `on`, which a right click opens: what was edited.
    pub(super) fn keep_menus(
        &mut self,
        ui: &Ui,
        area: &egui::Response,
        view: &mut ViewState,
        (a, on): (&Arrangement, Option<KeepUnder>),
    ) -> Option<EditEvent> {
        let edit = self.sign_menus(ui);
        let mut open = None;
        if let Some(KeepUnder::Kept(lane, kept)) = on
            && ui.input(|i| i.pointer.secondary_clicked())
        {
            self.keeps.menu = Some((lane, kept));
            open = Some(SetOpenCommand::Bool(true));
        }
        let Some((lane, kept)) = self.keeps.menu else {
            return edit;
        };
        let has_item = self.store.kept_stretch(kept.of).is_some_and(|k| k.item.is_some());
        let read_only = self.store.is_read_only().then_some(READ_ONLY);
        let picked = Popup::menu(area)
            .id(area.id.with("eventfull-kept-menu"))
            .open_memory(open)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .at_pointer_fixed()
            .show(|ui| {
                crate::theme::compact(ui);
                let go = built_in_entry(ui, keep_labels::GO_TO_ITEM, (!has_item).then_some(NO_ITEM));
                let let_go = built_in_entry(ui, keep_labels::LET_GO, read_only);
                if go || let_go {
                    ui.close();
                }
                (go, let_go)
            });
        let Some((go, let_go)) = picked.map(|r| r.inner) else {
            self.keeps.menu = None;
            return edit;
        };
        if go {
            self.go_to_kept(view, a, (lane, kept));
            ui.ctx().request_repaint();
        }
        if let_go {
            ui.ctx().request_repaint();
            return Some(self.let_kept_go(kept.of));
        }
        edit
    }

    /// The signs of the keep rules on the heads: a click opens a menu that keeps what just happened.
    fn sign_menus(&mut self, ui: &Ui) -> Option<EditEvent> {
        let mut keep = false;
        for (lane, rect) in self.head_rows.iter().filter_map(|row| Some((row.track, row.keep?))) {
            let Some(sign) = self.keeps.sign(lane) else { continue };
            let resp = ui.interact(rect, ui.scope_id().with(("eventfull-keep-sign", lane)), Sense::click());
            resp.widget_info(|| {
                let warning = sign.warning.as_ref().map(|w| format!(". {w}")).unwrap_or_default();
                WidgetInfo::labeled(Role::Button, true, format!("Keep rule: {}{warning}", sign.text))
            });
            if resp.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }
            let picked = Popup::menu(&resp).show(|ui| {
                crate::theme::compact(ui);
                built_in_entry(ui, keep_labels::JUST_HAPPENED, self.just_happened_off())
            });
            keep |= picked.is_some_and(|r| r.inner);
        }
        keep.then(|| {
            ui.ctx().request_repaint();
            self.keep_what_happened()
        })
    }
}
