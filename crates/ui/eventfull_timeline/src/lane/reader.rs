//! The one reader the small lanes of a window share (TL-377).
//!
//! It follows the store as the timeline does: one subscription, one list of tracks, and an epoch of opened runs that lasts
//! from one structural change to the next. Unlike the timeline it opens the runs of the tracks its lanes ask for and no
//! other, and lets go of those no lane asked for in [FRAMES_UNASKED_MAX] frames.
//!
//! A lane's body belongs to the lane. The reader keeps a [Stamp] of what each body was laid out from, by the address of
//! the body on the heap, and lays out only what a stamp no longer describes.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use egui::Context;
use eventfull_core::{ItemRef, RunId};
use eventfull_store::{
    Came, Catalogue, Change, LaneTrack, Missed, SplitTrack, Store, StoreError, Subscription, TrackFacts, TrackShape, Tracks,
};
use eventfull_time::{AxisAnchor, Clock, FloatSecs, Rounding, Tick};
use eventfull_view::away::Lacking;
use eventfull_view::decode::{Decoders, GraphFields};
use eventfull_view::events::{EventLayers, FlagTable};
use eventfull_view::filter::LaneFilter;
use eventfull_view::inspect::type_tree::{PartRole, Shape, TypeNode};
use eventfull_view::series::{DisplayUnit, RangeRule, SeriesBudget, SeriesLook, ValueAxisState};
use eventfull_view::{IdleMode, NO_SPANS, Orientation, TimeAxis, Viewport, Window};

use super::layout::{Common, DecodersRef, LaneAsk, LaneBody, LaneFrame, LayerBins, lay_out_lane};
use super::reads::filter::FilteredLane;
use super::reads::{Edge, LaneError, Readers, Runs, WaitsFor};
use super::refine::{REFINE_BYTES_PER_VIEW, Refine, coarse_of};
use super::routes::Routes;
use super::shade::{Filtered, ShadeOn};
use crate::small::LaneSource;
use crate::wake::Waker;
use crate::widget::clips::Shows;
use crate::widget::list::FrameReads;
use crate::widget::list::away::{RemoteLane, Waits};
use crate::widget::splits::graphs_of;
use crate::widget::{BIN_BUILD_COST_PER_LIST, info_read};

/// Frames a track stays open that no lane asks for: a panel closed for a moment opens again without a read.
const FRAMES_UNASKED_MAX: u64 = 60;

/// Paths without a number kept with the reason, per track; past them they are looked up again.
const REFUSED_PATHS_MAX: usize = 64;

/// A move of less than this many pixels of the screen is none. A little under one, so that a move by exactly a pixel
/// counts whichever way its arithmetic rounds.
const STILL_PX: f64 = 1.0 - 1e-3;

/// What a lane's source is among the store's tracks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Found {
    /// The lane to ask for: the track's own, or that of the number in its items.
    Lane(LaneTrack),
    /// The store has no such track yet, or its run does not say yet what its items are.
    Waiting,
    /// The track's items hold nothing at the path.
    NoField,
    /// What the track's items hold at the path is no number that draws as a graph.
    NotANumber,
    /// The run of the track could not be read, for this reason.
    Failed(String),
}

self_cell::self_cell!(
    /// The runs opened while their files stay as they are, and the reads kept over them.
    struct Epoch {
        owner: Runs,
        #[not_covariant]
        dependent: Readers,
    }
);

/// An epoch with no run open.
fn nothing_open() -> Epoch {
    Epoch::new(Runs::default(), |runs| Readers::new(runs))
}

/// A lane a small lane asked for.
#[derive(Debug, Clone, Copy)]
struct Asked {
    /// The frame it was last asked for in.
    frame: u64,
    /// The track whose data it draws: another than the lane for a number of its items.
    of: LaneTrack,
    /// Moves with each change of that track; no two changes give the same.
    revision: u64,
    /// How its value range follows its samples.
    rule: RangeRule,
}

/// The numbers in the items of a track a lane asked for.
struct Numbers {
    /// The run whose definitions they are of.
    run: RunId,
    /// How many type definitions the run had: one that comes later may tell what the items are.
    definitions: usize,
    fields: GraphFields,
    /// The lane of each, by its path in an item.
    lanes: Vec<(String, LaneTrack)>,
    /// Paths asked for that are no such number, each with the reason.
    refused: Vec<(String, Found)>,
}

/// What a layout depends on beside the ask, the value range and the decoders.
#[derive(Debug, Clone, Copy)]
struct Seen {
    /// What the ends of the window count from.
    anchor: AxisAnchor,
    /// The ends of the window.
    window: (FloatSecs, FloatSecs),
    /// The window's length on the screen, in points.
    len_px: f64,
    /// Seconds a point spans.
    s_per_px: f64,
    pixels_per_point: f32,
    orientation: Orientation,
    labels: bool,
    line_px: f64,
    moved_px: f64,
    /// The tick under the pointer, where it is on this lane.
    pointed: Option<Tick>,
    selected: Option<(LaneTrack, ItemRef)>,
    cursor: Option<Tick>,
    /// How far the track's run shows, on the track's clock.
    edge: Option<Tick>,
    /// The track counts the lanes' clock, so [Self::edge] has a place in the window.
    on_clock: bool,
    revision: u64,
    /// The answers the decoders had.
    answered: u64,
}

impl Seen {
    /// The axis a lane was laid out on, but for its folds.
    fn axis(&self, clock: &Clock) -> Option<TimeAxis> {
        let window = Window::new(self.anchor, self.window.0, self.window.1 - self.window.0).ok()?;
        TimeAxis::new(clock, window, Viewport::new(self.len_px)?, NO_SPANS, IdleMode::TrueTime).ok()
    }

    /// Whether `now` asks for the same size, looks and pointer.
    fn is_as_given(&self, now: &Self) -> bool {
        self.len_px == now.len_px
            && self.pixels_per_point == now.pixels_per_point
            && self.orientation == now.orientation
            && self.labels == now.labels
            && self.line_px == now.line_px
            && self.moved_px == now.moved_px
            && self.pointed == now.pointed
            && self.selected == now.selected
    }

    /// Whether a body laid out from `self` still shows what `now` asks for, on `axis` of `clock`.
    fn holds(&self, now: &Self, (clock, axis): (&Clock, &TimeAxis)) -> bool {
        if !self.is_as_given(now) || (self.revision, self.answered) != (now.revision, now.answered) {
            return false;
        }
        let px = f64::from(now.pixels_per_point);
        let Some(anchor_moved) = axis.offset_of(clock, self.anchor.tick) else {
            return false;
        };
        let end_still = |was: FloatSecs, is: FloatSecs| (anchor_moved.get() + was.get() - is.get()).abs() / now.s_per_px * px < STILL_PX;
        // a tick out of the window stands at its end, where a move shows nothing
        let along = |t: Tick| axis.offset_of(clock, t).map(|o| axis.along_clamped(o));
        let tick_still = |was: Option<Tick>, is: Option<Tick>| match (was, is) {
            (Some(a), Some(b)) => a == b || along(a).zip(along(b)).is_some_and(|(a, b)| (a - b).abs() * px < STILL_PX),
            (None, None) => true,
            _ => false,
        };
        end_still(self.window.0, now.window.0)
            && end_still(self.window.1, now.window.1)
            && tick_still(self.cursor, now.cursor)
            && (self.edge == now.edge || (now.on_clock && self.on_clock && tick_still(self.edge, now.edge)))
    }
}

/// What a body was laid out from.
struct Stamp {
    ask: LaneAsk,
    value: ValueAxisState,
    decoders: DecodersRef,
    seen: Seen,
    /// Its track may hold items past the edge it was held to: any move of the edge may show one.
    behind_edge: bool,
    /// The layout left something unread: the next one goes on.
    pending: bool,
    /// The frame it was last asked for in.
    frame: u64,
}

impl Stamp {
    /// Whether nothing but time and new items moved its lane on.
    fn moved_on(&self, (ask, value): (&LaneAsk, &ValueAxisState), (now, decoders): (&Seen, &DecodersRef)) -> bool {
        self.ask == *ask && self.value == *value && self.decoders == *decoders && self.seen.is_as_given(now) && now.pointed.is_none()
    }

    /// Whether its body still shows what is asked for.
    fn holds(&self, (ask, value): (&LaneAsk, &ValueAxisState), (now, decoders): (&Seen, &DecodersRef), on: (&Clock, &TimeAxis)) -> bool {
        // folds move with the idle stretches, which nothing here compares
        let settled = !self.pending && on.1.folds().is_empty() && !(self.behind_edge && self.seen.edge != now.edge);
        settled && self.ask == *ask && self.value == *value && self.decoders == *decoders && self.seen.holds(now, on)
    }
}

/// What a lane does when it is due while others are laid out in the same frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Turn {
    /// It is laid out at once: a person points at it.
    Now,
    /// It may wait a frame or a few, where nothing but time moved it on.
    MayWait,
}

/// What [LaneReader::lay_out] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Laid {
    /// The body was laid out.
    Anew,
    /// The body still shows what is asked for, or shows an older time because the bytes of this one are on another PC.
    Kept,
    /// The body shows the time of its last layout: other lanes went first. It is due in the next frame.
    Later,
}

/// The lanes laid out in one frame that only time moved on, where few are shown. The windows of lanes of one length move in
/// the same frame, so without a limit all of them are laid out in one frame and none in the next.
const TURNS_MIN: usize = 4;
/// The frames a lane waits at most: with many lanes more than [TURNS_MIN] have their turn in one frame.
const WAIT_FRAMES_MAX: usize = 8;

/// The lanes of `lanes` that may be laid out in one frame because time moved them on.
fn turns_of(lanes: usize) -> usize {
    lanes.div_ceil(WAIT_FRAMES_MAX).max(TURNS_MIN)
}

/// Which lanes are laid out in a frame: those that waited longest first.
#[derive(Debug, Default)]
struct Turns {
    /// The lanes that wait, those with a turn in this frame first.
    waiting: Vec<Waiting>,
    /// Turns nobody waited for.
    free: usize,
}

/// A lane that waits for its turn.
#[derive(Debug, Clone, Copy)]
struct Waiting {
    /// Its body's [address].
    body: usize,
    /// The frame it began to wait in.
    since: u64,
    /// The frame it was last due in.
    due: u64,
    has_turn: bool,
}

impl Turns {
    /// Gives the turns of frame `frame` to `lanes` lanes. One that was not due in the last frame is gone.
    fn begin(&mut self, frame: u64, lanes: usize) {
        let turns = turns_of(lanes);
        self.waiting.retain(|w| w.due + 1 == frame);
        self.waiting.sort_unstable_by_key(|w| (w.since, w.body));
        for (i, w) in self.waiting.iter_mut().enumerate() {
            w.has_turn = i < turns;
        }
        self.free = turns.saturating_sub(self.waiting.len());
    }

    /// Whether the lane of `body`, due in `frame`, is laid out in it; else it waits.
    fn take(&mut self, body: usize, frame: u64) -> bool {
        let at = self.waiting.iter().position(|w| w.body == body);
        let has_turn = at.and_then(|i| self.waiting.get(i)).is_some_and(|w| w.has_turn);
        if has_turn || self.free > 0 {
            if !has_turn {
                self.free -= 1;
            }
            if let Some(i) = at {
                self.waiting.swap_remove(i);
            }
            return true;
        }
        match at.and_then(|i| self.waiting.get_mut(i)) {
            Some(w) => w.due = frame,
            None => self.waiting.push(Waiting { body, since: frame, due: frame, has_turn: false }),
        }
        false
    }

    /// Counts a layout that could not wait.
    fn count(&mut self) {
        self.free = self.free.saturating_sub(1);
    }
}

/// Where the data of `body` is on the heap, which tells it from every other body while it lives; none before its first
/// layout.
fn address(body: &LaneBody) -> Option<usize> {
    fn of<T>(at: &T) -> usize {
        core::ptr::from_ref(at).addr()
    }
    Some(match body {
        LaneBody::Empty => return None,
        LaneBody::Events(b) => of(&**b),
        LaneBody::Series(b) => of(&**b),
        LaneBody::Packets(b) => of(&**b),
        LaneBody::Icons(b) => of(&**b),
        LaneBody::Pictures(b) => of(&**b),
        LaneBody::Clips(b) => of(&**b),
        LaneBody::Heatmap(b) => of(&**b),
        LaneBody::Failed(e) => of(&**e),
    })
}

/// Whether the layout that made `body` left something unread, of the numbers in `bins` too.
pub(crate) fn is_pending(body: &LaneBody, bins: Option<&LayerBins>) -> bool {
    match body {
        LaneBody::Events(l) => l.bins_pending || l.rows_pending || l.gone.is_pending,
        LaneBody::Packets(l) => l.events().bins_pending,
        LaneBody::Heatmap(l) => l.pending,
        LaneBody::Series(l) => (l.range_unread && l.range_waits.is_none()) || l.gone.is_pending || bins.is_some_and(|b| b.number.pending()),
        LaneBody::Icons(l) => l.range_unread && l.range_waits.is_none(),
        LaneBody::Clips(l) => l
            .clips
            .iter()
            .any(|(_, shows)| matches!(shows, Shows::Wave(w) if w.range_unread && w.range_waits.is_none())),
        LaneBody::Empty | LaneBody::Pictures(_) | LaneBody::Failed(_) => false,
    }
}

/// Whether `body` stands on the value range of a part of its samples, and the next of them are on another PC: no frame
/// reads them before they come.
pub(crate) fn is_range_waiting(body: &LaneBody) -> bool {
    match body {
        LaneBody::Series(l) => l.range_waits.is_some(),
        LaneBody::Icons(l) => l.range_waits.is_some(),
        LaneBody::Clips(l) => l.clips.iter().any(|(_, shows)| matches!(shows, Shows::Wave(w) if w.range_waits.is_some())),
        _ => false,
    }
}

/// Whether the track of `facts` may hold more than the edge let `readers` show. A series does not say.
fn is_behind_edge(readers: &Readers<'_>, facts: &TrackFacts) -> bool {
    let newest = readers.layers(facts.lane()).and_then(<[_]>::last);
    facts.live && newest.is_none_or(|l| l.own.end < l.reads().run_reads().end())
}

/// Whether a value of the type `node` holds something at `path`, a number or not.
fn holds_path(node: &TypeNode, path: &[&str]) -> bool {
    let Some((first, rest)) = path.split_first() else {
        return true;
    };
    match &node.shape {
        Shape::Struct { fields } => fields.iter().any(|f| f.name == *first && holds_path(&f.ty, rest)),
        Shape::Enum { variants } => variants.iter().filter(|v| v.name == *first).any(|v| match (rest, v.fields.as_slice()) {
            ([], _) => true,
            // a variant of one unnamed field stands for that field
            (_, [one]) if holds_path(&one.ty, rest) => true,
            ([name, below @ ..], fields) => fields.iter().any(|f| f.name == *name && holds_path(&f.ty, below)),
        }),
        Shape::Holds(parts) => parts.iter().any(|(role, ty)| match role {
            PartRole::Some | PartRole::Ok | PartRole::Err | PartRole::Boxed => holds_path(ty, path),
            PartRole::Element => first.parse::<u32>().is_ok() && holds_path(ty, rest),
            PartRole::Part(k) => first.parse::<u32>().is_ok_and(|n| n == *k) && holds_path(ty, rest),
        }),
        Shape::Plain | Shape::Quantity { .. } | Shape::Recursive | Shape::NameOnly | Shape::Cut => false,
    }
}

/// Adds how far the track of `facts` is written in run `run` to `edges`, as `store` has it now: what its writer said of the track,
/// which no other track of the run holds back, else the run's live edge. Nothing for a run not written here, or
/// whose writer said neither.
fn read_edge(store: &Store, (facts, run): (&TrackFacts, RunId), edges: &mut Vec<Edge>) {
    if (run == facts.run && !facts.live) || edges.iter().any(|e| e.is_of((run, facts.id), facts.clock)) {
        return;
    }
    let own = store.covered_of(run, facts.id, facts.clock);
    if let Some(at) = own.or_else(|| store.covered(run, facts.clock)) {
        edges.push(Edge { run, track: Some(facts.id), clock: facts.clock, at });
    }
}

/// What the [small lanes](crate::small) of a window read one store through: one subscription, one list of tracks, and each
/// run opened once however many lanes read it.
///
/// The host keeps one per store and calls [Self::follow] once a frame, before the first lane. The runs of a track are
/// opened when the first lane asks for it, and closed when no lane did for a while. A track whose items are a number each
/// is a graph of that number, with or without a path.
pub struct LaneReader {
    store: Arc<Store>,
    clock: Clock,
    decoders: Arc<Decoders>,
    now: Option<Tick>,
    /// Asks the window drawn in for a repaint when the store changes.
    waker: Waker,
    sub: Subscription,
    /// The store raised a change since [Self::follow] last looked.
    changed: Arc<AtomicBool>,
    /// Counts the calls of [Self::follow].
    frame: u64,
    /// The time of the frame, for what is kept of a lane's bins.
    time: Duration,
    /// What the lanes of this frame may still spend building bins.
    budget: u64,
    catalogue: Catalogue,
    /// The catalogue's tracks with the numbers of [Self::numbers] as lanes of their own.
    tracks: Arc<Tracks>,
    numbers: BTreeMap<LaneTrack, Numbers>,
    asked: BTreeMap<LaneTrack, Asked>,
    /// The last [Asked::revision] given.
    revision: u64,
    epoch: Epoch,
    /// The live edge of each track being written that a lane draws, read once a frame.
    edges: Vec<Edge>,
    bins: BTreeMap<LaneTrack, LayerBins>,
    /// The host's look of each lane it has one for.
    looks: BTreeMap<LaneTrack, Arc<SeriesLook>>,
    routes: Routes,
    /// By [address].
    stamps: BTreeMap<usize, Stamp>,
    turns: Turns,
    /// The last call of [Self::lay_out] left something unread.
    pending: bool,
    /// What is kept beside each lane's body over files of another PC, by its track and [address], with the frame it was
    /// laid out in.
    remotes: BTreeMap<(LaneTrack, usize), (u64, RemoteLane)>,
    /// What each such body that is not whole was last asked for, and what it lacks, by the same key.
    away: BTreeMap<(LaneTrack, usize), (Stamp, Lacking)>,
    /// What makes the coarse blocks of each such body exact, kept as [Self::remotes] is.
    refines: BTreeMap<(LaneTrack, usize), (u64, Refine)>,
    refine_bytes: u64,
    /// What the lane last found or laid out lacks, its bytes on another PC.
    lacking: Option<Lacking>,
    /// What the reads beside the lanes' own are made in: none waits for another PC or for a run to open.
    reads: FrameReads,
    /// The runs not open yet that the lanes of this frame show.
    front: BTreeSet<RunId>,
    /// The worst that a read lacked since [Self::came].
    missed: Option<Missed>,
    /// What had come when the runs were opened.
    came: Came,
    /// [FrameReads::answered] and what had come at the last look at the store.
    heard: (u64, Came),
    /// Bodies laid out so far.
    #[cfg(test)]
    laid_out: u64,
    /// Closed runs opened so far.
    #[cfg(test)]
    opened: u64,
}

impl LaneReader {
    /// A reader of `store` whose lanes count the ticks of `clock`.
    pub fn new(store: Arc<Store>, clock: Clock) -> Self {
        let sub = store.subscribe();
        let changed = Arc::new(AtomicBool::new(true));
        let waker = Waker::default();
        let (raised, woken) = (Arc::clone(&changed), waker.clone());
        sub.on_change(move || {
            raised.store(true, Ordering::Release);
            woken.wake();
        });
        let catalogue = Catalogue::new();
        let tracks = Arc::clone(catalogue.tracks());
        let (came, reads) = (store.came(), FrameReads::new(&store));
        Self {
            store,
            clock,
            decoders: Arc::default(),
            now: None,
            waker,
            sub,
            changed,
            frame: 0,
            time: Duration::ZERO,
            budget: BIN_BUILD_COST_PER_LIST,
            catalogue,
            tracks,
            numbers: BTreeMap::new(),
            asked: BTreeMap::new(),
            revision: 0,
            epoch: nothing_open(),
            edges: Vec::new(),
            bins: BTreeMap::new(),
            looks: BTreeMap::new(),
            routes: Routes::default(),
            stamps: BTreeMap::new(),
            turns: Turns::default(),
            pending: false,
            remotes: BTreeMap::new(),
            away: BTreeMap::new(),
            refines: BTreeMap::new(),
            refine_bytes: REFINE_BYTES_PER_VIEW,
            lacking: None,
            reads,
            front: BTreeSet::new(),
            missed: None,
            came,
            heard: (0, came),
            #[cfg(test)]
            laid_out: 0,
            #[cfg(test)]
            opened: 0,
        }
    }

    /// Decodes the items of the lanes with `decoders` from the next frame on. The same decoders again change nothing.
    pub fn set_decoders(&mut self, decoders: Arc<Decoders>) {
        if Arc::ptr_eq(&self.decoders, &decoders) {
            return;
        }
        self.decoders = decoders;
        // which numbers an item holds is theirs to say
        let reads = self.reads.clone();
        reads.read(|| self.read_numbers_again(|_, _| true));
    }

    /// Takes in what the store changed since the last frame, for a frame drawn in `ctx` at `now`. A later change asks `ctx`
    /// for a repaint; this call asks for none.
    pub fn follow(&mut self, ctx: &Context, now: Tick) {
        let reads = self.reads.clone();
        reads.read(|| self.follow_in(ctx, now));
    }

    /// [Self::follow] in the reader's own view.
    fn follow_in(&mut self, ctx: &Context, now: Tick) {
        self.waker.aim(ctx);
        self.frame += 1;
        self.turns.begin(self.frame, self.stamps.len());
        self.now = Some(now);
        self.time = Duration::try_from_secs_f64(ctx.input(|i| i.time)).unwrap_or_default();
        self.budget = BIN_BUILD_COST_PER_LIST;
        self.pending = false;
        self.close_unasked();
        if self.changed.swap(false, Ordering::AcqRel) {
            self.take_changes();
        }
        self.reads.opener().put_first(core::mem::take(&mut self.front));
        self.edges.clear();
        for (lane, asked) in &self.asked {
            if let Some(facts) = self.catalogue.tracks().get(asked.of) {
                read_edge(&self.store, (facts, lane.run.unwrap_or(facts.run)), &mut self.edges);
            }
        }
    }

    /// The store it reads.
    pub fn store(&self) -> &Arc<Store> {
        &self.store
    }

    /// The clock its lanes count.
    pub fn clock(&self) -> &Clock {
        &self.clock
    }

    /// What decodes the items of its lanes.
    pub fn decoders(&self) -> &Arc<Decoders> {
        &self.decoders
    }

    /// The time of the frame it last followed the store for; none before the first.
    pub fn now(&self) -> Option<Tick> {
        self.now
    }

    /// The lane that draws `source`, opened from now on. A number of an item is found by its path in the item's type,
    /// so it is found before any item holds it.
    pub(crate) fn find(&mut self, source: &LaneSource) -> Found {
        self.lacking = None;
        let reads = self.reads.clone();
        // what was missed before is not this lane's
        self.missed = self.missed.max(reads.take_missed());
        let found = reads.read(|| self.find_in(source));
        let missed = reads.take_missed();
        self.missed = self.missed.max(missed);
        // a track is not known before its run is open
        if let Some(why) = missed.max(self.catalogue.missed().filter(|_| matches!(found, Found::Waiting))) {
            self.lacking = Some(Lacking { why, stretches: Vec::new() });
        }
        found
    }

    /// [Self::find] in the reader's own view.
    fn find_in(&mut self, source: &LaneSource) -> Found {
        let path = source.field.as_deref().unwrap_or_default();
        let Some(facts) = self.catalogue.tracks().get(source.track) else {
            return Found::Waiting;
        };
        if !matches!(facts.kind, TrackShape::Events { .. }) {
            return if path.is_empty() { self.lane(source.track) } else { Found::NoField };
        }
        let of = facts.lane();
        if let Err(why) = self.learn_numbers(of) {
            return why;
        }
        let known = self.numbers.get(&of).and_then(|n| n.lanes.iter().find(|(p, _)| p == path));
        match known.map(|(_, lane)| *lane) {
            Some(lane) => self.lane(LaneTrack { run: source.track.run, ..lane }),
            None if path.is_empty() => self.lane(source.track),
            None => self.refuse(of, path),
        }
    }

    /// What is known of `track`, the lane of a number in a track's items or a track's own; none while the store has no
    /// such track. The first call for it opens its runs.
    pub(crate) fn facts(&mut self, track: LaneTrack) -> Option<&TrackFacts> {
        if !self.ask(track) {
            return None;
        }
        self.tracks.get(track)
    }

    /// The unit of the values of lane `track`: the host's look of it says, else the type of its numbers; none until a
    /// layout read one.
    pub(crate) fn unit(&self, track: LaneTrack) -> DisplayUnit<'_> {
        if let Some(look) = self.looks.get(&track).filter(|l| !l.unit.is_empty()) {
            return look.unit.display();
        }
        let field = self.bins.get(&track).and_then(|b| b.number.field());
        field.map_or_else(DisplayUnit::default, |f| f.unit())
    }

    /// How far the track of lane `track` is written, on [Self::clock], as its writer said by this frame; none for a run no
    /// longer written, one whose writer said nothing, and a track no map places there.
    pub(crate) fn written_to(&mut self, track: LaneTrack) -> Option<Tick> {
        let facts = self.tracks.stored(track)?;
        let run = track.run.unwrap_or(facts.run);
        let at = self.edges.iter().find(|e| e.is_of((run, facts.id), facts.clock))?.at;
        let map = self.routes.get(self.tracks.clock_graph(), facts.run, facts.clock, self.clock.key());
        match map.ok()? {
            None => Some(at),
            Some(map) => map.segment_at(at)?.map(at, Rounding::Floor),
        }
    }

    /// Whether the last call of [Self::lay_out] left something unread, to be read by the same call in the next frame.
    pub(crate) fn pending(&self) -> bool {
        self.pending
    }

    /// What the body last laid out lacks, its bytes on another PC; None where it is whole. Without a
    /// stretch where the lane itself is not found yet for that reason.
    pub fn lacking(&self) -> Option<&Lacking> {
        self.lacking.as_ref()
    }

    /// Lays `ask`'s track out into `body` on the value range `value`, as `frame` says and along `axis`, which counts
    /// [Self::clock]; `width` measures its texts.
    ///
    /// Answers `false` and leaves `body` as it is where it shows all of that already: the track did not change, and
    /// the window, the cursor and the run's edge moved by less than a pixel of the screen since `body` was laid out.
    /// A body is known by its place on the heap, so two lanes may draw one track. The frame's lists of clips, pictures
    /// and lanes shown in place of others are not compared: a small lane has none.
    ///
    /// Over files of another PC, where some of the lane's bytes are not here yet, the body stays as it was, moved to
    /// `axis`. The answer is `false` then and [Self::lacking] says what is missing.
    ///
    /// # Errors
    ///
    /// Why the track did not lay out. The next call tries again.
    pub(crate) fn lay_out(
        &mut self,
        (ask, value): (&LaneAsk, &ValueAxisState),
        (frame, axis, turn): (LaneFrame<'_>, &TimeAxis, Turn),
        width: &dyn Fn(&str) -> f64,
        body: &mut LaneBody,
    ) -> Result<Laid, LaneError> {
        let reads = self.reads.clone();
        let laid = reads.read(|| self.lay_out_in((ask, value), (frame, axis, turn), width, body))?;
        self.refine(ask.track, axis, body);
        Ok(laid)
    }

    /// What one lane may fetch from another PC to make its coarse blocks exact once it stands still (TL-378), in bytes: 0
    /// for none. It is [REFINE_BYTES_PER_VIEW](super::REFINE_BYTES_PER_VIEW) unless said otherwise.
    pub fn set_refine_bytes(&mut self, bytes: u64) {
        self.refine_bytes = bytes;
    }

    /// Asks for the times the coarse blocks of `body` lack, once it is whole and stands still.
    fn refine(&mut self, track: LaneTrack, axis: &TimeAxis, body: &LaneBody) {
        let Some(at) = address(body) else { return };
        let key = (track, at);
        if coarse_of(body).is_empty() && !self.refines.contains_key(&key) {
            return;
        }
        let Self { refines, epoch, frame, refine_bytes, lacking, .. } = self;
        let (seen, refine) = refines.entry(key).or_default();
        *seen = *frame;
        refine.follow(*frame, axis);
        if lacking.is_some() {
            return;
        }
        epoch.with_dependent(|_, readers| {
            refine.look((*frame, axis, None, *refine_bytes), [(track, body)].into_iter(), |lane, f| {
                if let Some(layers) = readers.layers(lane) {
                    f(EventLayers::Many(layers));
                }
            });
        });
        if refine.is_due() {
            self.waker.wake();
        }
    }

    /// [Self::lay_out] in the reader's own view, the lane's reads in the lane's.
    fn lay_out_in(
        &mut self,
        (ask, value): (&LaneAsk, &ValueAxisState),
        (frame, axis, turn): (LaneFrame<'_>, &TimeAxis, Turn),
        width: &dyn Fn(&str) -> f64,
        body: &mut LaneBody,
    ) -> Result<Laid, LaneError> {
        self.pending = false;
        self.lacking = None;
        if !self.ask(ask.track) {
            return Err(LaneError::NotReadable);
        }
        if let Some(asked) = self.asked.get_mut(&ask.track) {
            asked.rule = ask.follow;
        }
        let seen = self.seen(ask.track, &frame, axis).ok_or(LaneError::NotReadable)?;
        let was = address(body);
        if let Some(stamp) = was.and_then(|at| self.stamps.get_mut(&at))
            && stamp.holds((ask, value), (&seen, frame.decoders), (&self.clock, axis))
        {
            stamp.frame = self.frame;
            return Ok(Laid::Kept);
        }
        let key = (ask.track, was.unwrap_or_default());
        if let Some((stamp, lacking)) = self.away.get_mut(&key)
            && stamp.holds((ask, value), (&seen, frame.decoders), (&self.clock, axis))
        {
            stamp.frame = self.frame;
            self.lacking = Some(lacking.clone());
            if let Some((frame, _)) = self.remotes.get_mut(&key) {
                *frame = self.frame;
            }
            // its runs go on being opened before the others
            self.waits_of(ask.track, axis);
            return Ok(Laid::Kept);
        }
        self.away.remove(&key);
        let moved_on = |(_, s): &(usize, &mut Stamp)| turn == Turn::MayWait && s.moved_on((ask, value), (&seen, frame.decoders));
        match was.and_then(|at| Some((at, self.stamps.get_mut(&at)?))).filter(moved_on) {
            Some((at, stamp)) if !self.turns.take(at, self.frame) => {
                stamp.frame = self.frame;
                self.pending = true;
                return Ok(Laid::Later);
            }
            Some(_) => {}
            None => self.turns.count(),
        }
        let stamp = was.and_then(|at| self.stamps.remove(&at));
        let waits = self.epoch.with_dependent(|_, readers| readers.waits());
        let behind_edge = if self.store.is_file_system() && waits.is_none() {
            self.remotes.remove(&(ask.track, was.unwrap_or_default()));
            self.lay_out_anew((ask, value), (frame, axis), width, body)?
        } else {
            // kept by the body it lays out, a lane with none yet by its track
            let kept = self.remotes.remove(&(ask.track, was.unwrap_or_default()));
            let mut remote = kept.map_or_else(RemoteLane::default, |(_, remote)| remote);
            // drawn before anything was away: it stays until what replaces it is here
            if let Some(drawn) = stamp.and_then(|s| s.seen.axis(&self.clock)) {
                remote.begin(&drawn, body);
            }
            remote.turn_to(axis);
            let opened = self.epoch.with_dependent(|_, readers| readers.away());
            let clock = self.clock.clone();
            let waits = self.waits_of(ask.track, axis);
            remote.wait_for(self.waits_for(ask.track), BTreeSet::new());
            remote.begin_reads();
            let mut behind = false;
            let laid = remote.lay_out((axis, &clock), body, (opened, waits), &mut |on, body, _| {
                behind = self.lay_out_anew((ask, value), (frame, on), width, body)?;
                Ok(())
            });
            self.missed = self.missed.max(remote.missed());
            self.remotes.insert((ask.track, address(body).unwrap_or_default()), (self.frame, remote));
            if let Some(away) = laid? {
                let lacking = away.body_lacks();
                let stamp = Stamp {
                    ask: *ask,
                    value: value.clone(),
                    decoders: frame.decoders.clone(),
                    seen,
                    behind_edge: true,
                    pending: false,
                    frame: self.frame,
                };
                self.away.insert((ask.track, address(body).unwrap_or_default()), (stamp, lacking.clone()));
                self.lacking = Some(lacking);
                return Ok(Laid::Kept);
            }
            behind
        };
        self.pending = is_pending(body, self.bins.get(&ask.track));
        if let Some(at) = address(body) {
            let stamp = Stamp {
                ask: *ask,
                value: value.clone(),
                decoders: frame.decoders.clone(),
                seen,
                behind_edge,
                pending: self.pending,
                frame: self.frame,
            };
            self.stamps.insert(at, stamp);
        }
        Ok(Laid::Anew)
    }

    /// Reads `filter` against lane `track` as `body` shows it on `axis`, into `out` (TL-387); what the lane shows is read
    /// again where the body `is_anew`.
    pub(crate) fn filter(
        &mut self,
        (track, filter, is_anew): (LaneTrack, &LaneFilter, bool),
        (axis, body): (&TimeAxis, &LaneBody),
        out: &mut Option<Filtered>,
    ) {
        let reads = self.reads.clone();
        let Self { store, clock, tracks, epoch, routes, bins, .. } = self;
        let tracks = &Arc::clone(tracks);
        let Some(facts) = tracks.stored(track) else {
            *out = None;
            return;
        };
        let lane = (&FilteredLane { tracks, track, pictures: false, instead: None }, false);
        let filtered = reads.read(|| {
            epoch.with_dependent_mut(|_, readers| match out.take() {
                Some(mut f) => {
                    let is_same = f.is_of(filter);
                    f.set(filter);
                    if is_anew || !is_same {
                        f.renew(store, readers, lane);
                    } else {
                        f.go_on();
                    }
                    f
                }
                None => Filtered::read(store, readers, lane, filter.clone()),
            })
        });
        let filtered = out.insert(filtered);
        let on = ShadeOn {
            axis,
            axis_clock: clock,
            map: routes.get(tracks.clock_graph(), facts.run, facts.clock, clock.key()).ok().flatten(),
            rows: bins.get(&track).map(|b| &b.rows),
        };
        let shading = core::mem::take(&mut filtered.body);
        let read = |f: &Filtered, layers: EventLayers<'_, '_>| {
            let mut out = shading;
            f.shade(body, layers, on, &mut out);
            out
        };
        filtered.body = if filtered.is_of_items() {
            let shaded = reads.read(|| {
                epoch.with_dependent_mut(|_, readers| readers.with_layers(store, (facts, track.run), |layers| read(filtered, layers)))
            });
            // a lane that does not read is drawn as one without a filter
            shaded.unwrap_or_default()
        } else {
            read(filtered, EventLayers::Many(&[]))
        };
        self.pending |= filtered.is_looking();
    }

    /// What of lane `lane` is not open yet.
    fn waits_for(&self, lane: LaneTrack) -> WaitsFor {
        let Some(facts) = self.tracks.stored(lane) else {
            return WaitsFor::default();
        };
        self.epoch.with_dependent(|_, readers| readers.waits_for(facts, lane.run))
    }

    /// The stretches of lane `lane` on `axis` whose runs are not open yet: they are opened before the others.
    fn waits_of(&mut self, lane: LaneTrack, axis: &TimeAxis) -> Waits {
        let Self { tracks, epoch, routes, clock, front, .. } = self;
        // a lane of one run alone waits for that run, not for the track's others
        let Some(facts) = tracks.stored(lane) else {
            return Waits::default();
        };
        epoch.with_dependent(|_, readers| {
            if readers.away().is_some() {
                front.insert(lane.run.unwrap_or(facts.run));
            }
            if lane.run.is_some() {
                return Waits::default();
            }
            let map = routes.get(tracks.clock_graph(), facts.run, facts.clock, clock.key());
            Waits::of(readers.waiting(facts.lane()), (axis, clock, map.ok().flatten()), front)
        })
    }

    /// Lays `ask`'s track out into `body` whatever it shows; whether the track may hold more past its run's edge.
    fn lay_out_anew(
        &mut self,
        (ask, value): (&LaneAsk, &ValueAxisState),
        (frame, axis): (LaneFrame<'_>, &TimeAxis),
        width: &dyn Fn(&str) -> f64,
        body: &mut LaneBody,
    ) -> Result<bool, LaneError> {
        #[cfg(test)]
        {
            self.laid_out += 1;
        }
        let tracks = Arc::clone(&self.tracks);
        let facts = tracks.get(ask.track).ok_or(LaneError::NotReadable)?;
        let stored = tracks.stored(ask.track).ok_or(LaneError::NotReadable)?;
        match frame.decoders.0.series_look(&facts.label) {
            Some(look) => self.looks.insert(ask.track, look),
            None => self.looks.remove(&ask.track),
        };
        if let Some(bins) = self.bins.get_mut(&ask.track) {
            bins.caches.iter_mut().for_each(|c| c.set_now(self.time));
        }
        let Self { store, clock, now, budget, asked, epoch, edges, bins, routes, .. } = self;
        let view = clock.key();
        let map = routes.get(tracks.clock_graph(), facts.run, facts.clock, view).map_err(LaneError::Route);
        epoch.with_dependent_mut(|_, readers| {
            // a run whose writer said no edge shows up to the frame's now
            readers.pin(edges, *now, view);
            readers.follow(asked.iter().map(|(lane, a)| (*lane, a.rule)));
            let common = Common {
                main: axis,
                tracks: &tracks,
                frame,
                width,
                flags: &FlagTable::default(),
                value,
                series: SeriesBudget::default(),
            };
            let lane = (facts, f64::from(ask.across_px), Some(value));
            lay_out_lane(store, readers, (&common, axis, map), (lane, ask), (body, bins, budget))?;
            Ok(is_behind_edge(readers, stored))
        })
    }

    /// What a layout of lane `track` depends on now; none for a lane nobody asked for.
    fn seen(&self, track: LaneTrack, frame: &LaneFrame<'_>, axis: &TimeAxis) -> Option<Seen> {
        let facts = self.tracks.stored(track)?;
        let revision = self.asked.get(&track)?.revision;
        let on_clock = facts.clock == self.clock.key();
        let run = track.run.unwrap_or(facts.run);
        let said = self.edges.iter().find(|e| e.is_of((run, facts.id), facts.clock)).map(|e| e.at);
        Some(Seen {
            anchor: axis.anchor(),
            window: (axis.start(), axis.end()),
            len_px: axis.len_px(),
            s_per_px: axis.s_per_px(),
            pixels_per_point: frame.pixels_per_point,
            orientation: frame.orientation,
            labels: frame.labels,
            line_px: frame.line_px,
            moved_px: frame.moved_px,
            pointed: frame.pointed.filter(|(t, _)| *t == track).map(|(_, tick)| tick),
            selected: frame.selected,
            cursor: frame.cursor,
            edge: said.or(self.now.filter(|_| on_clock)),
            on_clock,
            revision,
            answered: frame.decoders.0.answered(),
        })
    }

    /// Lane `lane`, asked for from now on.
    fn lane(&mut self, lane: LaneTrack) -> Found {
        if self.ask(lane) { Found::Lane(lane) } else { Found::Waiting }
    }

    /// Notes that a lane asks for `lane` in this frame, its runs opened with the first; false where the store has no such
    /// track.
    fn ask(&mut self, lane: LaneTrack) -> bool {
        let Some(facts) = self.tracks.stored(lane) else {
            return false;
        };
        if let Some(asked) = self.asked.get_mut(&lane) {
            asked.frame = self.frame;
            return true;
        }
        let of = facts.lane();
        read_edge(&self.store, (facts, lane.run.unwrap_or(facts.run)), &mut self.edges);
        // a lane of one run alone reads that run, whoever reads the track
        let is_open = lane.run.is_none() && self.asked.iter().any(|(l, a)| a.of == of && l.run.is_none());
        self.revision += 1;
        let asked = Asked {
            frame: self.frame,
            of,
            revision: self.revision,
            rule: RangeRule::default(),
        };
        self.asked.insert(lane, asked);
        if !is_open {
            self.open_asked();
        }
        true
    }

    /// Lets go of the tracks no lane asked for in the last [FRAMES_UNASKED_MAX] frames, and of the stamps of bodies not
    /// asked for since.
    fn close_unasked(&mut self) {
        let frame = self.frame;
        let is_old = |asked: u64| frame.saturating_sub(asked) > FRAMES_UNASKED_MAX;
        self.stamps.retain(|_, s| !is_old(s.frame));
        self.remotes.retain(|_, (frame, _)| !is_old(*frame));
        self.away.retain(|_, (s, _)| !is_old(s.frame));
        self.refines.retain(|_, (frame, _)| !is_old(*frame));
        let before = self.asked.len();
        self.asked.retain(|_, a| !is_old(a.frame));
        if self.asked.len() == before {
            return;
        }
        let Self { asked, bins, looks, numbers, .. } = self;
        bins.retain(|t, _| asked.contains_key(t));
        looks.retain(|t, _| asked.contains_key(t));
        let had = numbers.len();
        numbers.retain(|of, _| asked.values().any(|a| a.of == *of));
        if numbers.len() != had {
            self.list_tracks();
        }
        self.open_asked();
    }

    /// Takes in what the store raised since the last look.
    fn take_changes(&mut self) {
        let changes = self.sub.take();
        let came = self.store.came();
        let answered = self.reads.answered();
        let (was_answered, was_come) = core::mem::replace(&mut self.heard, (answered, came));
        self.reads.opener().begin();
        self.missed = self.missed.max(self.reads.take_missed());
        // what a read made of bytes that were not here is not kept once some came
        let again = self.came.may_read_on(came, self.missed);
        if again {
            (self.missed, self.came) = (None, came);
            self.numbers.values_mut().for_each(|n| n.refused.clear());
        }
        let Self { store, epoch, catalogue, .. } = self;
        epoch.with_dependent_mut(|_, readers| readers.changed(store));
        // a failed snapshot leaves the catalogue as it was; the next change tries again
        let moved = catalogue.refresh(store, &changes).unwrap_or(false);
        self.revision += 1;
        let revision = self.revision;
        let touched = moved || self.epoch.borrow_owner().touched(&changes);
        if !self.store.is_file_system() && !touched && changes.is_empty() {
            let besides = answered != was_answered || was_come.may_read_on(came, Some(Missed::Opening));
            self.take_arrivals(besides);
            return;
        }
        if touched || again {
            if moved {
                self.read_numbers_again(|numbers, facts| numbers.run != facts.run);
            }
            self.asked.values_mut().for_each(|a| a.revision = revision);
            if touched {
                self.reads.opener().renew();
                // what the epoch read is let go before the runs are opened again
                self.epoch = nothing_open();
            }
            self.open_asked();
            self.reads.opener().let_go();
            return;
        }
        self.take_definitions(&changes);
        let written: BTreeSet<_> = changes
            .iter()
            .filter_map(|c| match c {
                Change::Track { track, .. } => Some(*track),
                Change::Run { .. } | Change::Covered { .. } | Change::Project { .. } => None,
            })
            .collect();
        for asked in self.asked.values_mut().filter(|a| written.contains(&a.of.track)) {
            asked.revision = revision;
        }
    }

    /// Has the lanes that lacked something that came laid out again, where nothing but bytes of another PC came or a run
    /// opened. `besides` the lanes' own reads, something may be found that was not.
    fn take_arrivals(&mut self, besides: bool) {
        let mut due: BTreeSet<LaneTrack> = BTreeSet::new();
        due.extend(self.remotes.iter().filter(|(_, (_, lane))| lane.is_answered()).map(|((t, _), _)| *t));
        due.extend(self.refines.iter().filter(|(_, (_, refine))| refine.may_show_any()).map(|((t, _), _)| *t));
        let Self { store, epoch, reads, asked, tracks, .. } = self;
        for lane in asked.keys() {
            let Some(facts) = tracks.stored(*lane) else { continue };
            if reads.read(|| epoch.with_dependent_mut(|_, readers| readers.late_came(store, facts))) {
                due.insert(*lane);
            }
        }
        if due.is_empty() && !besides {
            return;
        }
        self.open_asked();
        self.reads.opener().let_go();
        if besides {
            for ((lane, body), (_, remote)) in &self.remotes {
                if remote.may_show_opened(&self.waits_for(*lane), self.away.contains_key(&(*lane, *body))) {
                    due.insert(*lane);
                }
            }
        }
        let revision = self.revision;
        self.asked.iter_mut().filter(|(t, _)| due.contains(t)).for_each(|(_, a)| a.revision = revision);
    }

    /// Reads the numbers again of the tracks that had none, where `changes` say that their run may define more types now.
    fn take_definitions(&mut self, changes: &[Change]) {
        let said = |run: RunId| changes.iter().any(|c| matches!(c, Change::Covered { run: r } if *r == run));
        let is_new = |n: &Numbers| {
            let defined = || self.store.described(n.run).is_ok_and(|d| d.bundles.len() != n.definitions);
            n.fields.is_empty() && said(n.run) && defined()
        };
        let due: BTreeSet<RunId> = self.numbers.values().filter(|n| is_new(n)).map(|n| n.run).collect();
        if !due.is_empty() {
            self.read_numbers_again(|numbers, _| numbers.fields.is_empty() && due.contains(&numbers.run));
            // the reads keep the definitions they were made with
            self.open_asked();
            let revision = self.revision;
            self.asked.values_mut().for_each(|a| a.revision = revision);
        }
    }

    /// Opens the runs of the tracks asked for and lets the others go; one that is open stays so. What was read through
    /// them is read again at the next layout, but for the value ranges being read, which go on.
    fn open_asked(&mut self) {
        let mut was = core::mem::replace(&mut self.epoch, nothing_open());
        let (mut followed, mut ranges) = was.with_dependent_mut(|_, readers| (readers.take_followed(), readers.take_part_ranges()));
        let of: BTreeSet<LaneTrack> = self.asked.values().map(|a| a.of).collect();
        let tracks = &self.tracks;
        let facts = || of.iter().filter_map(|t| tracks.stored(*t));
        followed.retain(|run, _| facts().any(|f| f.run == *run));
        ranges.retain(|lane, _| of.contains(lane));
        let peeked: BTreeSet<RunId> = self.asked.keys().filter_map(|t| t.run).collect();
        let runs = Runs::open_some(&self.store, tracks, (facts(), &peeked), was.into_owner());
        #[cfg(test)]
        {
            self.opened += runs.opened;
        }
        self.epoch = Epoch::new(runs, |runs| Readers::with_followed(runs, followed).with_part_ranges(ranges));
    }

    /// Lists the numbers in the items of events track `of` as lanes, once; why not, where they are not known.
    fn learn_numbers(&mut self, of: LaneTrack) -> Result<(), Found> {
        if self.numbers.contains_key(&of) {
            return Ok(());
        }
        match self.read_numbers(of) {
            Ok(Some(numbers)) => {
                self.numbers.insert(of, numbers);
                self.list_tracks();
                Ok(())
            }
            Ok(None) => Err(Found::Waiting),
            // the change that brings its bytes has the lane ask again
            Err(e) if e.is_away() => Err(Found::Waiting),
            Err(e) => Err(Found::Failed(e.to_string())),
        }
    }

    /// The numbers in the items of events track `of`; none while its run does not describe it.
    fn read_numbers(&self, of: LaneTrack) -> Result<Option<Numbers>, StoreError> {
        let Some(facts) = self.catalogue.tracks().get(of) else {
            return Ok(None);
        };
        let described = match self.store.described(facts.run) {
            Ok(d) => d,
            // a run just begun has not said everything yet
            Err(_) if facts.live => return Ok(None),
            Err(e) => return Err(e),
        };
        Ok(described.track_by_id(facts.id).map(|def| Numbers {
            run: facts.run,
            definitions: described.bundles.len(),
            fields: graphs_of(&self.decoders, (def, &described)),
            lanes: Vec::new(),
            refused: Vec::new(),
        }))
    }

    /// Reads the numbers again of the tracks `is_due` says so of, given the numbers and the track's facts now, and lists
    /// the tracks anew. Those of a track that is gone, or does not read, are let go: the next lane asks again.
    fn read_numbers_again(&mut self, is_due: impl Fn(&Numbers, &TrackFacts) -> bool) {
        let was = core::mem::take(&mut self.numbers);
        let mut numbers = BTreeMap::new();
        for (of, kept) in was {
            let Some(facts) = self.catalogue.tracks().get(of) else { continue };
            let kept = if is_due(&kept, facts) {
                self.read_numbers(of).ok().flatten()
            } else {
                Some(kept)
            };
            if let Some(kept) = kept {
                numbers.insert(of, kept);
            }
        }
        self.numbers = numbers;
        self.list_tracks();
    }

    /// Lists the catalogue's tracks with the numbers known as lanes of their own.
    fn list_tracks(&mut self) {
        let from = self.catalogue.tracks();
        let split = |(of, n): (&LaneTrack, &Numbers)| SplitTrack {
            lane: *of,
            // the counters too: a lane that names one draws it
            paths: n.fields.drawn(true),
            items: true,
        };
        let split: Vec<SplitTrack> = self.numbers.iter().map(split).filter(|s| !s.paths.is_empty()).collect();
        // a version is never given twice, whichever way the tracks came by it
        let last = self.tracks.version();
        let tracks = if from.version() == 0 || (split.is_empty() && from.version() > last) {
            Arc::clone(from)
        } else {
            Arc::new(from.with_fields(&split, from.version().max(last + 1)))
        };
        for n in self.numbers.values_mut() {
            n.lanes.clear();
        }
        for lane in tracks.facts().map(TrackFacts::lane) {
            if let Some(field) = tracks.field(lane)
                && let Some(n) = self.numbers.get_mut(&field.of)
            {
                n.lanes.push((field.path.clone(), lane));
            }
        }
        // a lane that draws items one frame and a graph of them the next keeps its id, not what was read for it
        let was = core::mem::replace(&mut self.tracks, tracks);
        let tracks = &self.tracks;
        self.bins
            .retain(|t, _| tracks.get(*t).is_some() && tracks.field(*t).is_some() == was.field(*t).is_some());
    }

    /// Why the items of events track `of`, whose numbers are known, have no graph at `path`; found once per path.
    fn refuse(&mut self, of: LaneTrack, path: &str) -> Found {
        let known = self.numbers.get(&of).and_then(|n| n.refused.iter().find(|(p, _)| p == path));
        if let Some((_, why)) = known {
            return why.clone();
        }
        let why = self.why_no_number(of, path);
        if why == Found::Waiting {
            return why;
        }
        if let Some(numbers) = self.numbers.get_mut(&of) {
            if numbers.refused.len() >= REFUSED_PATHS_MAX {
                numbers.refused.clear();
            }
            numbers.refused.push((path.to_owned(), why.clone()));
        }
        why
    }

    /// What the type of the items of events track `of` holds at `path`, where it is no number to graph.
    fn why_no_number(&self, of: LaneTrack, path: &str) -> Found {
        let facts = self.catalogue.tracks().get(of);
        let described = facts.map(|facts| self.store.described(facts.run));
        if matches!(&described, Some(Err(e)) if e.is_away()) {
            return Found::Waiting;
        }
        let tree = facts.zip(described).and_then(|(facts, described)| {
            let described = described.ok()?;
            let def = described.track_by_id(facts.id)?;
            info_read::tree(def, &described, self.decoders.known_types())
        });
        let segments: Vec<&str> = path.split('.').collect();
        match tree {
            Some(tree) if holds_path(&tree.root, &segments) => Found::NotANumber,
            _ => Found::NoField,
        }
    }
}

#[cfg(test)]
#[expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]
mod tests {
    use eventfull_core::{ProducerOwned, RunRecordOwned};
    use eventfull_samples::streams::{self, READINGS, READINGS_LABEL, Reading, readings_bundle};
    use eventfull_samples::{frames, ns_clock};
    use eventfull_store::describe::track_def_id;
    use eventfull_store::{Aborted, CloseAs, EventsWriter, MemoryBound, RunOptions, StoreOptions, StoreWriter};
    use eventfull_view::heatmap::HeatmapFloor;
    use eventfull_view::{IdleMode, NO_SPANS, Viewport, Window};
    use shrink_wrap::SerializeShrinkWrapOwned;
    use ww_tape::{Ends, EventsDef, Segment, TrackDefOwned, TrackKindOwned, TrackNum, track_key};
    use ww_version::{FullVersionOwned, VersionOwned};

    use super::*;

    /// Tracks of a run of [Meters].
    const TRACKS: usize = 20;
    /// Ticks between two readings: 1 ms.
    const STEP: i64 = 1_000_000;
    /// The window a test draws: 100 ms over 100 points, a step to a point.
    const WINDOW: i64 = 100 * STEP;
    /// Batches of readings a test writes at most until the store drops a piece.
    const BATCHES_MAX: usize = 400;

    fn memory() -> Arc<Store> {
        let bound = MemoryBound::dropping(eventfull_store::MEMORY_BYTES_MIN);
        Arc::new(Store::memory(StoreOptions::deterministic(), bound).expect("a memory store"))
    }

    /// A run being written with [TRACKS] tracks of readings.
    struct Meters {
        run: StoreWriter,
        clock_number: u32,
        tracks: Vec<EventsWriter>,
        lanes: Vec<LaneTrack>,
        /// Tells the tracks of one run from those of another.
        name: &'static str,
    }

    impl Meters {
        /// A run whose tracks name a type no definition is at hand of.
        fn begin_undefined(store: &Store, name: &'static str) -> Self {
            let record = RunRecordOwned {
                producer: ProducerOwned {
                    id: name.to_owned(),
                    version: FullVersionOwned::new("meters".into(), VersionOwned::new(0, 1, 0)),
                    git_sha: "0".to_owned(),
                },
                settings: None,
                inputs: Vec::new(),
                covers: None,
                application: None,
                aliases: Vec::new(),
                covers_parts: Vec::new(),
            };
            let mut run = store.begin_run(&record, RunOptions::deterministic()).expect("a run");
            let clock_number = run.add_clock(&ns_clock().expect("a clock")).expect("added");
            let mut meters = Self { run, clock_number, tracks: Vec::new(), lanes: Vec::new(), name };
            for _ in 0..TRACKS {
                meters.add();
            }
            meters
        }

        /// As [Self::begin_undefined], with the types of its items defined.
        fn begin(store: &Store, name: &'static str) -> Self {
            let mut meters = Self::begin_undefined(store, name);
            meters.define();
            meters
        }

        fn define(&mut self) {
            let bundle = readings_bundle();
            let hash = ww_self::signature::api_hash(&bundle);
            self.run.add_bundle(&hash, &bundle).expect("the readings' types");
        }

        /// One more track of readings.
        fn add(&mut self) {
            let label = format!("{}.{READINGS_LABEL}[{}]", self.name, self.tracks.len());
            let hash = ww_self::signature::api_hash(&readings_bundle());
            let number = u32::try_from(self.tracks.len() + 1).expect("a few tracks");
            let def = TrackDefOwned {
                number: TrackNum::new(number),
                key: track_key(0x5a11, &[Segment::Name(&label)]),
                items: streams::items(&hash, &READINGS, Some(eventfull_datagen::bundled::WIRE)),
                kind: TrackKindOwned::Events(EventsDef { ends: Ends::Instants, flags: false }),
                label,
                ..frames::frames_def(self.clock_number)
            };
            self.tracks.push(self.run.add_events_track(&def).expect("a track"));
            self.lanes.push(LaneTrack::of(track_def_id(&def)));
        }

        fn push(&mut self, track: usize, at: i64, reading: &Reading) {
            let payload = reading.to_ww_bytes_owned().expect("writes");
            self.tracks[track].push(Tick(at), Tick(at), 0, &payload).expect("a reading");
        }

        /// A reading of every track at each of the first `n` steps.
        fn fill(&mut self, n: i64) {
            for k in 0..n {
                for track in 0..self.tracks.len() {
                    self.push(track, k * STEP, &streams::reading(Some(5.0), k as f32));
                }
            }
        }

        /// Ends the run and puts its tracks on the timeline.
        fn close(mut self, store: &Store) {
            self.tracks.clear();
            let run = self.run.close(CloseAs::Closed).expect("closed").id;
            let tracks: Vec<_> = self.lanes.iter().map(|l| l.track).collect();
            store.put(run, &tracks, None, Aborted::Refuse).expect("put");
        }

        fn current(&self, track: usize) -> LaneSource {
            LaneSource { track: self.lanes[track], field: Some("current".to_owned()) }
        }
    }

    fn reader(store: &Arc<Store>) -> LaneReader {
        LaneReader::new(Arc::clone(store), ns_clock().expect("a clock"))
    }

    fn follow(reader: &mut LaneReader) {
        reader.follow(&Context::default(), Tick(WINDOW));
    }

    /// Lays the lane of `source` out into `body` over [WINDOW] from tick `from`.
    fn draw_from(reader: &mut LaneReader, source: &LaneSource, from: i64, body: &mut LaneBody) -> Result<bool, LaneError> {
        let Found::Lane(track) = reader.find(source) else {
            panic!("the lane is found");
        };
        assert!(reader.facts(track).is_some(), "a lane that is found is known");
        let clock = reader.clock().clone();
        let decoders = DecodersRef(Arc::clone(reader.decoders()));
        let anchor = AxisAnchor::new(clock.key(), Tick(from));
        let window = Window::new(anchor, FloatSecs::of(0.0), FloatSecs::of(WINDOW as f64 * 1e-9)).expect("a window");
        let axis = TimeAxis::new(&clock, window, Viewport::new(100.0).expect("positive"), NO_SPANS, IdleMode::TrueTime).expect("an axis");
        let ask = LaneAsk {
            across_px: 40.0,
            ..LaneAsk::of(track, None, HeatmapFloor::default())
        };
        let frame = LaneFrame::still(&clock, &decoders, 12.0);
        let laid = reader.lay_out((&ask, &ValueAxisState::default()), (frame, &axis, Turn::Now), &|t| t.len() as f64 * 6.0, body);
        laid.map(|laid| laid == Laid::Anew)
    }

    /// Draws the lanes of `sources` in a frame of their own until nothing is left unread.
    fn settle(reader: &mut LaneReader, sources: &[LaneSource], bodies: &mut [LaneBody]) {
        for _ in 0..100 {
            follow(reader);
            let mut more = false;
            for (source, body) in sources.iter().zip(bodies.iter_mut()) {
                more |= draw_from(reader, source, 0, body).expect("laid out");
            }
            if !more {
                return;
            }
        }
        panic!("the lanes come to rest");
    }

    #[test]
    fn every_lane_that_moves_on_has_its_turn_and_few_in_one_frame() {
        for (lanes, turns_a_frame, wait_max) in [(3, 3, 1), (20, 4, 5), (64, 8, 8), (256, 32, 8)] {
            let mut turns = Turns::default();
            let mut last = vec![0_u64; lanes];
            for frame in 1..=40 {
                turns.begin(frame, lanes);
                // all are due in every frame, asked in the same order
                let went: Vec<_> = (0..lanes).filter(|lane| turns.take(*lane, frame)).collect();
                assert_eq!(went.len(), turns_a_frame, "frame {frame} of {lanes} lanes");
                for lane in went {
                    assert!(frame - last[lane] <= wait_max, "lane {lane} of {lanes} waited from {} to {frame}", last[lane]);
                    last[lane] = frame;
                }
            }
            assert!(last.iter().all(|at| 40 - at < wait_max), "none of {lanes} lanes is left out: {last:?}");
        }
    }

    #[test]
    fn a_lane_that_is_gone_keeps_no_turn() {
        let mut turns = Turns::default();
        turns.begin(1, 20);
        assert_eq!((0..20).filter(|lane| turns.take(*lane, 1)).count(), TURNS_MIN);
        // the lanes that wait are closed: in the frame after the next every turn is free
        turns.begin(2, 20);
        turns.begin(3, 20);
        assert_eq!((100..120).filter(|lane| turns.take(*lane, 3)).count(), TURNS_MIN);
    }

    fn empty_bodies(n: usize) -> Vec<LaneBody> {
        (0..n).map(|_| LaneBody::Empty).collect()
    }

    /// The first item the lane of `source` reads.
    fn first_item(reader: &LaneReader, source: &LaneSource) -> Option<u64> {
        reader
            .epoch
            .with_dependent(|_, readers| readers.layers(source.track)?.first()?.reads().run_reads().first())
    }

    #[test]
    fn a_run_is_opened_once_for_all_its_lanes_and_one_nobody_asks_for_never() {
        let store = memory();
        let mut asked = Meters::begin(&store, "asked");
        asked.fill(10);
        let sources: Vec<_> = (0..TRACKS).map(|k| asked.current(k)).collect();
        asked.close(&store);
        let mut other = Meters::begin(&store, "other");
        other.fill(10);
        other.close(&store);

        let mut reader = reader(&store);
        follow(&mut reader);
        assert_eq!(reader.opened, 0, "no lane asked yet");
        let mut bodies = empty_bodies(TRACKS);
        settle(&mut reader, &sources, &mut bodies);
        assert_eq!(reader.opened, 1, "twenty lanes read one run, and the other run stays closed");
    }

    #[test]
    fn a_write_to_one_track_lays_out_the_lanes_of_that_track_alone() {
        let store = memory();
        let mut meters = Meters::begin(&store, "live");
        meters.fill(10);
        let sources: Vec<_> = (0..TRACKS).map(|k| meters.current(k)).collect();
        let mut reader = reader(&store);
        let mut bodies = empty_bodies(TRACKS);
        settle(&mut reader, &sources, &mut bodies);

        meters.push(7, 20 * STEP, &streams::reading(Some(5.0), 1.0));
        let before = reader.laid_out;
        follow(&mut reader);
        let drawn: Vec<bool> = sources
            .iter()
            .zip(&mut bodies)
            .map(|(s, b)| draw_from(&mut reader, s, 0, b).expect("laid out"))
            .collect();
        let expected: Vec<bool> = (0..TRACKS).map(|k| k == 7).collect();
        assert_eq!(drawn, expected);
        assert_eq!(reader.laid_out, before + 1);
    }

    #[test]
    fn two_lanes_of_one_track_are_each_laid_out() {
        let store = memory();
        let mut meters = Meters::begin(&store, "live");
        meters.fill(10);
        let twice = [meters.current(3), meters.current(3)];
        let mut reader = reader(&store);
        let mut bodies = empty_bodies(2);
        settle(&mut reader, &twice, &mut bodies);
        for body in &bodies {
            assert!(matches!(body, LaneBody::Series(_)), "a number draws as a graph");
        }
        meters.push(3, 20 * STEP, &streams::reading(Some(5.0), 1.0));
        follow(&mut reader);
        for (source, body) in twice.iter().zip(&mut bodies) {
            assert!(draw_from(&mut reader, source, 0, body).expect("laid out"), "each has a body of its own");
        }
    }

    #[test]
    fn a_piece_dropped_under_a_lane_that_shows_it_is_let_go() {
        let store = memory();
        let mut meters = Meters::begin(&store, "live");
        meters.fill(10);
        let source = [meters.current(0)];
        let mut reader = reader(&store);
        let mut bodies = empty_bodies(1);
        settle(&mut reader, &source, &mut bodies);
        assert_eq!(first_item(&reader, &source[0]), Some(0), "the lane shows the first reading");

        // readings that do not pack, so the store reaches its bound soon
        let mut noise = 1_u32;
        let mut number = || {
            noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            f32::from_bits(noise & 0x3fff_ffff)
        };
        let mut at = 10;
        for _ in 0..BATCHES_MAX {
            for _ in 0..1000 {
                let mut reading = streams::reading(Some(number()), number());
                (reading.axis.x, reading.axis.y) = (number(), number());
                meters.push(0, at * STEP, &reading);
                at += 1;
            }
            meters.tracks[0].seal().expect("sealed");
            store.cut().expect("a new piece");
            follow(&mut reader);
            draw_from(&mut reader, &source[0], 0, &mut bodies[0]).expect("a lane over a dropped piece still lays out");
            if first_item(&reader, &source[0]) != Some(0) {
                break;
            }
        }
        assert!(
            first_item(&reader, &source[0]).is_none_or(|o| o > 0),
            "the store dropped a piece and the reader its items"
        );
        settle(&mut reader, &source, &mut bodies);
    }

    #[test]
    fn a_run_that_ends_is_followed() {
        let store = memory();
        let mut meters = Meters::begin(&store, "live");
        meters.fill(10);
        let source = [meters.current(0)];
        let mut reader = reader(&store);
        let mut bodies = empty_bodies(1);
        settle(&mut reader, &source, &mut bodies);
        assert!(reader.facts(source[0].track).expect("known").live);
        assert_eq!(reader.opened, 0, "a run being written is read from its writer");

        meters.close(&store);
        follow(&mut reader);
        assert!(draw_from(&mut reader, &source[0], 0, &mut bodies[0]).expect("laid out"));
        assert!(!reader.facts(source[0].track).expect("known").live);
        assert_eq!(reader.opened, 1, "a run that ended is read from its pieces");
    }

    #[test]
    fn a_run_and_a_track_that_come_later_are_found() {
        let store = memory();
        let mut reader = reader(&store);
        follow(&mut reader);
        let mut meters = Meters::begin(&store, "live");
        meters.fill(10);
        assert_eq!(reader.find(&meters.current(0)), Found::Waiting, "the frame began before the run");
        follow(&mut reader);
        assert!(matches!(reader.find(&meters.current(0)), Found::Lane(_)));

        meters.add();
        let late = meters.current(TRACKS);
        assert_eq!(reader.find(&late), Found::Waiting);
        meters.push(TRACKS, 0, &streams::reading(Some(5.0), 1.0));
        follow(&mut reader);
        assert!(draw_from(&mut reader, &late, 0, &mut LaneBody::Empty).expect("laid out"));
    }

    #[test]
    fn a_number_is_found_once_its_type_is_defined() {
        let store = memory();
        let mut meters = Meters::begin_undefined(&store, "live");
        let mut reader = reader(&store);
        follow(&mut reader);
        assert_eq!(reader.find(&meters.current(0)), Found::NoField, "nothing says what the items hold");
        meters.define();
        follow(&mut reader);
        assert!(matches!(reader.find(&meters.current(0)), Found::Lane(_)));
    }

    #[test]
    fn a_window_that_moved_by_less_than_a_pixel_is_no_move() {
        let store = memory();
        let mut meters = Meters::begin(&store, "live");
        meters.fill(10);
        let source = meters.current(0);
        let mut reader = reader(&store);
        let mut bodies = empty_bodies(1);
        settle(&mut reader, core::slice::from_ref(&source), &mut bodies);
        let mut moved_to = |from: i64| draw_from(&mut reader, &source, from, &mut bodies[0]).expect("laid out");
        assert!(!moved_to(STEP / 3));
        assert!(!moved_to(2 * STEP / 3), "two thirds of a pixel from where it was laid out");
        assert!(moved_to(STEP), "small moves add up to a pixel");
        assert!(!moved_to(STEP));
    }

    #[test]
    fn a_track_nobody_asks_for_is_closed_and_opens_again() {
        let store = memory();
        let mut meters = Meters::begin(&store, "closed");
        meters.fill(10);
        let source = [meters.current(0)];
        meters.close(&store);
        let mut reader = reader(&store);
        let mut bodies = empty_bodies(1);
        settle(&mut reader, &source, &mut bodies);

        for _ in 0..FRAMES_UNASKED_MAX {
            follow(&mut reader);
        }
        assert_eq!((reader.asked.len(), reader.opened), (1, 1), "a panel may come back within the frames");
        follow(&mut reader);
        assert!(reader.asked.is_empty(), "nobody asked for the track");
        assert!(reader.stamps.is_empty(), "no body is known any more");
        assert!(reader.numbers.is_empty() && reader.bins.is_empty(), "nothing read of it is kept");
        assert!(draw_from(&mut reader, &source[0], 0, &mut bodies[0]).expect("laid out"));
        assert_eq!(reader.opened, 2);
    }

    #[test]
    fn a_path_without_a_number_says_what_is_there() {
        let store = memory();
        let meters = Meters::begin(&store, "live");
        let mut reader = reader(&store);
        follow(&mut reader);
        let mut at = |path: &str| reader.find(&LaneSource { track: meters.lanes[0], field: Some(path.to_owned()) });
        assert!(matches!(at("axis.x"), Found::Lane(_)));
        assert_eq!(at("axis"), Found::NotANumber);
        assert_eq!(at("on"), Found::NotANumber);
        assert_eq!(at("power"), Found::NoField);
        assert_eq!(at("axis.z"), Found::NoField);
        assert_eq!(at("axis.z"), Found::NoField, "the second answer is kept from the first");
        let whole = LaneSource { track: meters.lanes[0], field: None };
        assert_eq!(reader.find(&whole), Found::Lane(meters.lanes[0]), "without a path the items draw as they are");
    }
}
