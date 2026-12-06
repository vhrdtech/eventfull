//! The worker thread of a timeline: it follows the store, keeps the track catalogue and lays out the lanes a frame
//! asks for into a draw list, while the UI thread draws the last list it finished.
//!
//! The worker lays a request out as of its frame: the store may have gained items and samples since, past the
//! cursor the frame drew. The request carries the live edges its frame read, and every read of a run being written
//! stops at its edge ([Readers::pin]).
//!
//! Two draw lists take turns: the UI thread draws one while the worker fills the other, and each returns to the other
//! side through the exchange, so a warm frame allocates nothing on either thread.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use egui::{Context, FontId};
use eventfull_core::{ItemRef, RunId, TrackId};
use eventfull_store::{Catalogue, ItemTimes, Store, Subscription, TrackFacts, TrackShape, Tracks};
use eventfull_time::{AxisAnchor, Clock, ClockKey, ClockMap, Tick, TickSpan};
use eventfull_view::decode::{DecoderKind, Decoders, ItemLooks, LaneDecoder, TOOLTIP_ITEMS_MAX, Tooltip};
use eventfull_view::events::{
    BinCache, CountScale, EventLane, EventLaneInput, EventLayers, FlagTable, GroupGlyph, ItemTime, StateLaneInput,
};
use eventfull_view::icons::{IconKey, IconLane, IconLaneInput, IconStates, IconTrack, LaneForm};
use eventfull_view::jump::Neighbours;
use eventfull_view::packets::{LaneLook, PacketLane, PacketLaneInput, RowRule};
use eventfull_view::series::{
    Channels, CursorReadout, Digits, DigitsFrom, DisplayUnit, Extents, NumberWidth, SeriesBudget, SeriesLane, SeriesLaneInput,
    ValueAxisState,
};
use eventfull_view::sheet::{Sheet, TrackSheetInput, track_sheet};
use eventfull_view::{IdleMode, LaneMap, NO_SPANS, Orientation, TimeAxis, Viewport, Window};

use super::convert::{self, ConvertAsk, Converted};
use super::glyphs::Glyphs;
use super::pictures::Pictured;
use super::reads::{Edge, LaneError, Readers, Runs};
use super::routes::Routes;
use super::settings::SnapAsk;

/// What one list may spend building bins from the store over all its lanes, in items walked (TL-94).
///
/// A lane whose bins are not built by then draws the store's segments, and the next list builds on.
pub const BIN_BUILD_COST_PER_LIST: u64 = 200_000;

/// One lane a frame asks for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct LaneAsk {
    /// The track.
    pub track: TrackId,
    /// The lane body's thickness across the axis, in points.
    pub across_px: f32,
    /// The value range it shares with the other asks of this key: an overlay lane's series of one value type, drawn
    /// as one lane of channels (TRK-18): the lane's host and which of its ranges. None follows its own track.
    pub range: Option<RangeKey>,
    /// The clock of its lane group when that clock has no map to the view's (TL-23): the lane is laid out on that
    /// clock's own axis. None is the view's axis.
    pub clock: Option<ClockKey>,
    /// How an events track draws: glyphs or packet rows (E14).
    pub look: LaneLook,
    /// Where its packet rows merge (S8).
    pub rows: RowRule,
    /// Where its glyph lane draws an item alone: where it shows, or at its start (TL-142).
    pub time: ItemTime,
    /// The significant digits it writes values with, its readout one more (TL-45).
    pub digits: Digits,
    /// Where a series lane counts them: at its range's larger bound, or over its span (TL-45).
    pub digits_from: DigitsFrom,
    /// What a series lane writes at the cursor between two samples (TRK-2).
    pub readout: CursorReadout,
    /// How wide a series lane writes its numbers (TL-157).
    pub width: NumberWidth,
    /// How the lane draws its track: as its kind draws it, or as icons (TL-162).
    pub form: LaneForm,
    /// The host handed frames for its track: the lane shows them as tiles (TL-38).
    pub pictures: bool,
}

/// A shared value range of a request: an overlay lane's host and which of its two ranges.
pub(crate) type RangeKey = (TrackId, u8);

/// What a frame asks the worker to lay out.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Request {
    /// The view's reference clock.
    pub clock: Clock,
    /// The view's window.
    pub window: Window,
    /// Where the run starts on the view's clock: a lane group on a clock of its own has its first item there (TL-23).
    /// None puts it at the window's anchor.
    pub origin: Option<Tick>,
    /// Where the run ends on the view's clock, a live run's newest tick: a state track's last state runs to it (TL-46).
    /// None runs it to the window's end. A run being written without an edge in [Self::edges] shows up to it.
    pub end: Option<Tick>,
    /// The live edge of each run being written that the lanes show, read when the frame was built
    /// ([Store::covered]): its tracks show nothing past it, whatever the store has gained since (TRK-2).
    pub edges: Vec<Edge>,
    /// The lanes' length along the axis, in points.
    pub along_px: f64,
    /// Which way time runs.
    pub orientation: Orientation,
    /// The cursor, for a series lane's value at it.
    pub cursor: Option<eventfull_time::Tick>,
    /// Whether event lanes lay out labels.
    pub labels: bool,
    /// The label font and its line height in points.
    pub font: (FontId, f64),
    /// The visible lanes, in paint order.
    pub lanes: Vec<LaneAsk>,
    /// The items under the pointer, to read for a tooltip.
    pub hover: Option<HoverAsk>,
    /// The series lane under the pointer and the tick of the view's clock there, for its channels' values in a
    /// tooltip (TL-131).
    pub pointed: Option<(TrackId, eventfull_time::Tick)>,
    /// What decodes the items of event lanes.
    pub decoders: DecodersRef,
    /// The selected item: its packet row is outlined and its card laid out.
    pub selected: Option<(TrackId, u64)>,
    /// The tracks whose info windows are open: each gets its sheet (TL-143).
    pub info: Vec<TrackId>,
    /// The track of the lane under the pointer on the view's axis, for where its jump buttons go (TL-27).
    pub jump: Option<TrackId>,
    /// A selection to turn into another form (IX-2).
    pub convert: Option<ConvertAsk>,
    /// Items whose spans on their tracks' clocks a comment's anchors need, sorted (MRK-5).
    pub spans: Vec<ItemRef>,
    /// A tick the pointer gave the cursor and the track whose nearest sample or item it snaps to (TL-156).
    pub snap: Option<SnapAsk>,
}

/// Decoders compared by identity: a request changes when they are replaced.
#[derive(Debug, Clone, Default)]
pub(crate) struct DecodersRef(pub Arc<Decoders>);

impl PartialEq for DecodersRef {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// Items under the pointer: a mark of an event lane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HoverAsk {
    /// The lane's track.
    pub track: TrackId,
    /// The mark's items.
    pub ordinals: core::ops::Range<u64>,
}

/// The items under the pointer, read.
#[derive(Debug, Default)]
pub(crate) struct Hovered {
    /// What was asked; none when nothing is under the pointer.
    pub ask: Option<HoverAsk>,
    /// The first [TOOLTIP_ITEMS_MAX] of them.
    pub items: Vec<ItemTimes>,
    /// Where each shows when its decoder says that is not its start: a packet's presentation tick (TL-142).
    pub shown: Vec<Option<Tick>>,
    /// Their decoded lines.
    pub tooltip: Tooltip,
}

impl Request {
    /// Makes this `other`, keeping its room: a warm copy allocates nothing.
    fn copy_from(&mut self, other: &Self) {
        if self.clock != other.clock {
            self.clock.clone_from(&other.clock);
        }
        self.window = other.window;
        self.origin = other.origin;
        self.end = other.end;
        if self.edges != other.edges {
            self.edges.clone_from(&other.edges);
        }
        self.along_px = other.along_px;
        self.orientation = other.orientation;
        self.cursor = other.cursor;
        self.labels = other.labels;
        if self.font != other.font {
            self.font.clone_from(&other.font);
        }
        self.lanes.clone_from(&other.lanes);
        self.hover.clone_from(&other.hover);
        self.pointed = other.pointed;
        if self.decoders != other.decoders {
            self.decoders.clone_from(&other.decoders);
        }
        self.selected = other.selected;
        self.info.clone_from(&other.info);
        self.jump = other.jump;
        self.convert.clone_from(&other.convert);
        if self.spans != other.spans {
            self.spans.clone_from(&other.spans);
        }
        self.snap = other.snap;
    }
}

/// A lane body laid out, its room kept between frames.
#[derive(Debug, Default)]
pub(crate) enum LaneBody {
    /// Nothing laid out yet.
    #[default]
    Empty,
    /// An event lane.
    Events(Box<EventLane>),
    /// A series lane.
    Series(Box<SeriesLane>),
    /// A packet lane (E14).
    Packets(Box<PacketLane>),
    /// An icon lane (TL-162).
    Icons(Box<IconLane>),
    /// A picture lane, tiled on the UI thread from what the worker found (TL-38).
    Pictures(Box<Pictured>),
    /// Why it could not be laid out.
    Failed(Arc<LaneError>),
}

/// The lanes of one request, laid out.
#[derive(Debug)]
pub(crate) struct DrawList {
    /// The request it answers, counted from 1; 0 answers none.
    pub answered: u64,
    /// The tracks it was laid out from.
    pub tracks: Arc<Tracks>,
    /// Each track's body, kept for tracks out of view too until the catalogue drops them.
    pub lanes: BTreeMap<TrackId, LaneBody>,
    /// The window and the length along, in points, each body was laid out over: a list drawn after the window moved
    /// is drawn moved with it (TL-175).
    pub laid_over: BTreeMap<TrackId, (Window, f64)>,
    /// The items under the pointer.
    pub hovered: Hovered,
    /// The window of each lane group on a clock of its own that the request asked for (TL-23).
    pub clocks: Vec<OwnClock>,
    /// A lane's bins were not all built within the list's budget: the worker lays the request out again (TL-94).
    pub pending: bool,
    /// How long the worker took to lay it out.
    pub took: Duration,
    /// How long each lane it laid out took, its reads included, in the request's order.
    pub lane_times: Vec<(TrackId, Duration)>,
    /// The sheet of each track the request asked for, or why it was not written (TL-143).
    pub info: Vec<super::info::TrackSheet>,
    /// Each laid out track's kind and item type, `packets · eventfull_core Packet`, kept until the catalogue drops it.
    pub kinds: BTreeMap<TrackId, String>,
    /// Whether each laid out track can draw as icons: a series or a state track (TL-162); kept like [Self::kinds].
    pub iconable: BTreeMap<TrackId, bool>,
    /// Where the jumps of the lane the request named go (TL-27).
    pub jump: Option<Jump>,
    /// The selection the request asked to convert, converted (IX-2).
    pub converted: Option<Converted>,
    /// The spans of the items the request named, in its order: none for an item that did not read (MRK-5).
    pub spans: Vec<(ItemRef, Option<TickSpan>)>,
    /// The snap the request asked for and where it goes: the nearest sample or item, none where the track has none
    /// on the view's clock (TL-156).
    pub snapped: Option<(SnapAsk, Option<Tick>)>,
}

/// Where the jumps of a lane go from a window (TL-27), as the worker read them.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Jump {
    /// The lane's track.
    pub track: TrackId,
    /// The window they were read from.
    pub window: Window,
    /// The ticks they go to, or why the track did not read.
    pub ends: Result<Neighbours, String>,
}

/// A lane group's clock without a map to the view's, and the window its lanes were laid out over (TL-23).
#[derive(Debug, Clone)]
pub(crate) struct OwnClock {
    /// The clock.
    pub clock: Clock,
    /// Its window: the view's span and offset in seconds, from the group's own origin.
    pub window: Window,
}

impl DrawList {
    pub(crate) fn new(tracks: Arc<Tracks>) -> Self {
        Self {
            answered: 0,
            tracks,
            lanes: BTreeMap::new(),
            laid_over: BTreeMap::new(),
            hovered: Hovered::default(),
            clocks: Vec::new(),
            pending: false,
            took: Duration::ZERO,
            lane_times: Vec::new(),
            info: Vec::new(),
            kinds: BTreeMap::new(),
            iconable: BTreeMap::new(),
            jump: None,
            converted: None,
            spans: Vec::new(),
            snapped: None,
        }
    }
}

/// What the UI thread and the worker hand each other, under one lock.
struct Exchange {
    /// The latest request and its number.
    request: Option<(u64, Request)>,
    /// The store raised a change since the worker last looked.
    store_changed: bool,
    /// The timeline is dropped: the worker ends.
    stop: bool,
    /// A list the worker finished and the UI thread has not taken.
    ready: Option<DrawList>,
    /// A list the UI thread gave back for the worker to fill.
    spare: Option<DrawList>,
    /// The worker waits for work, done with everything it was handed: no request repaint or read under way.
    parked: bool,
}

/// The exchange and its wake.
struct Shared {
    exchange: Mutex<Exchange>,
    /// Wakes the worker.
    wake: Condvar,
    /// Wakes a UI thread waiting for a list.
    ready: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Exchange> {
        self.exchange.lock().expect("no panic holds the timeline's exchange")
    }
}

/// The UI thread's handle of the worker.
pub(crate) struct Worker {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
    /// The number of the last request sent.
    asked: u64,
}

impl Worker {
    /// Starts the worker over `store`; it asks `ctx` for a repaint whenever a list is ready.
    pub(crate) fn start(store: Arc<Store>, ctx: Context, options: super::TimelineOptions) -> std::io::Result<Self> {
        let shared = Arc::new(Shared {
            exchange: Mutex::new(Exchange {
                request: None,
                store_changed: true,
                stop: false,
                ready: None,
                spare: None,
                parked: false,
            }),
            wake: Condvar::new(),
            ready: Condvar::new(),
        });
        let s = Arc::clone(&shared);
        // spirit-level: allow(ui-raw-spawn) expires=2027-06-30 the widget's one worker: named, asks for a repaint with every list, joined on drop; vhrd_egui has no spawn wrapper yet
        let thread = std::thread::Builder::new().name("eventfull-timeline".to_owned()).spawn(move || {
            if let Some(f) = options.worker_start {
                f();
            }
            run(&store, &ctx, &s, (options.bin_build_cost, options.series_budget));
        })?;
        Ok(Self { shared, thread: Some(thread), asked: 0 })
    }

    /// Asks for `request` to be laid out, unless it is the one asked last.
    pub(crate) fn ask(&mut self, request: &Request) {
        let mut x = self.shared.lock();
        if x.request.as_ref().is_some_and(|(_, r)| r == request) {
            return;
        }
        self.asked += 1;
        match &mut x.request {
            Some((n, r)) => {
                *n = self.asked;
                r.copy_from(request);
            }
            None => x.request = Some((self.asked, request.clone())),
        }
        drop(x);
        self.shared.wake.notify_one();
    }

    /// The number of the last request sent, 0 before the first.
    pub(crate) fn asked(&self) -> u64 {
        self.asked
    }

    /// Waits up to `timeout` for a finished list; true when one is there.
    pub(crate) fn wait(&self, timeout: std::time::Duration) -> bool {
        let x = self.shared.lock();
        let (x, _) = self
            .shared
            .ready
            .wait_timeout_while(x, timeout, |x| x.ready.is_none())
            .expect("no panic holds the timeline's exchange");
        x.ready.is_some()
    }

    /// Waits up to `timeout` for the worker to park with nothing to do and no list waiting; true when it has.
    pub(crate) fn wait_parked(&self, timeout: std::time::Duration) -> bool {
        let x = self.shared.lock();
        let (x, _) = self
            .shared
            .ready
            .wait_timeout_while(x, timeout, |x| !x.parked || x.ready.is_some())
            .expect("no panic holds the timeline's exchange");
        x.parked && x.ready.is_none()
    }

    /// Swaps `shown` for the newest finished list, if there is one, and hands the old one back to be filled.
    pub(crate) fn take(&self, shown: &mut DrawList) -> bool {
        let mut x = self.shared.lock();
        let Some(ready) = x.ready.take() else { return false };
        let old = core::mem::replace(shown, ready);
        x.spare = Some(old);
        drop(x);
        // a worker that saw a change while it held no list waits for this one
        self.shared.wake.notify_one();
        true
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.shared.lock().stop = true;
        self.shared.wake.notify_one();
        if let Some(t) = self.thread.take() {
            // a worker that panicked has nothing left to stop
            t.join().ok();
        }
    }
}

/// What the worker keeps across epochs.
struct State {
    sub: Subscription,
    catalogue: Catalogue,
    /// The latest request and its number.
    request: Option<(u64, Request)>,
    /// The list being filled, when the worker holds one.
    next: Option<DrawList>,
    /// The number of the last request answered.
    done: u64,
    /// The last list left bins to build: lay the request out again once a list is at hand.
    pending: bool,
    /// The axis of the last request, kept for its room.
    axis: Option<TimeAxis>,
    /// Each events lane's bins, a cache per layer, kept across epochs: a cache sees new and dropped items itself.
    bins: BTreeMap<TrackId, LayerBins>,
    /// Label glyph widths, measured once each.
    glyphs: Glyphs,
    /// The shared value ranges of the request, by key, kept for their room.
    ranges: Vec<(RangeKey, ValueAxisState)>,
    /// The lane groups on clocks of their own, kept across epochs: each keeps its origin once found.
    own: Vec<OwnAxis>,
    /// The maps from the lanes' clocks to the view's (TL-23).
    routes: Routes,
    /// What a list may spend building bins.
    bin_build_cost: u64,
    /// What a series lane may read per point.
    series_budget: SeriesBudget,
    /// The origin of the caches' time.
    started: Instant,
}

/// Why an epoch ended.
enum Ended {
    /// The catalogue moved, or the files of a run opened changed: open the runs again.
    Structure,
    /// The timeline is dropped.
    Stop,
}

/// The worker's loop: one epoch per structural change.
fn run(store: &Store, ctx: &Context, shared: &Arc<Shared>, (bin_build_cost, series_budget): (u64, SeriesBudget)) {
    let sub = store.subscribe();
    let woken = Arc::clone(shared);
    sub.on_change(move || {
        woken.lock().store_changed = true;
        woken.wake.notify_one();
    });
    let catalogue = Catalogue::new();
    let next = Some(DrawList::new(Arc::clone(catalogue.tracks())));
    let mut st = State {
        sub,
        catalogue,
        request: None,
        next,
        done: 0,
        pending: false,
        axis: None,
        bins: BTreeMap::new(),
        glyphs: Glyphs::new(),
        ranges: Vec::new(),
        own: Vec::new(),
        routes: Routes::default(),
        bin_build_cost,
        series_budget,
        started: Instant::now(),
    };
    loop {
        let runs = Runs::open(store, st.catalogue.tracks());
        let mut readers = Readers::new(&runs);
        match epoch(store, ctx, shared, &mut st, (&runs, &mut readers)) {
            Ended::Structure => {}
            Ended::Stop => return,
        }
    }
}

/// Serves requests and store changes while the runs opened stay valid: wait, lay out, hand the list over.
fn epoch(store: &Store, ctx: &Context, shared: &Shared, st: &mut State, (runs, readers): (&Runs, &mut Readers<'_>)) -> Ended {
    loop {
        let changed = {
            let mut x = shared.lock();
            loop {
                if x.stop {
                    return Ended::Stop;
                }
                if st.next.is_none() {
                    st.next = x.spare.take();
                }
                let asked = x.request.as_ref().is_some_and(|(n, _)| *n != st.done);
                if st.next.is_some() && (asked || x.store_changed || st.pending) {
                    break;
                }
                x.parked = true;
                shared.ready.notify_all();
                x = shared.wake.wait(x).expect("no panic holds the timeline's exchange");
                x.parked = false;
            }
            if let Some((n, r)) = &x.request {
                match &mut st.request {
                    Some((m, q)) => {
                        *m = *n;
                        q.copy_from(r);
                    }
                    None => st.request = Some((*n, r.clone())),
                }
            }
            core::mem::take(&mut x.store_changed)
        };
        if changed {
            let changes = st.sub.take();
            readers.changed(store);
            // a failed snapshot leaves the catalogue as it was; the next change tries again
            let moved = st.catalogue.refresh(store, &changes).unwrap_or(false);
            if moved || runs.touched(&changes) {
                // what this epoch read is let go before the runs are opened again; the request is served then
                shared.lock().store_changed = true;
                return Ended::Structure;
            }
        }
        let Some(mut list) = st.next.take() else { continue };
        let tracks = st.catalogue.tracks();
        if let Some((n, r)) = &st.request {
            let lanes = Lanes {
                tracks,
                axis: &mut st.axis,
                bins: &mut st.bins,
                glyphs: &mut st.glyphs,
                ranges: &mut st.ranges,
                own: &mut st.own,
                routes: &mut st.routes,
                budget: st.bin_build_cost,
                series: st.series_budget,
                now: st.started.elapsed(),
            };
            let started = Instant::now();
            lay_out(store, ctx, readers, lanes, r, &mut list);
            list.took = started.elapsed();
            list.answered = *n;
            st.done = *n;
            st.pending = list.pending;
        } else if !Arc::ptr_eq(&list.tracks, tracks) {
            list.tracks = Arc::clone(tracks);
        }
        shared.lock().ready = Some(list);
        shared.ready.notify_all();
        ctx.request_repaint();
    }
}

/// What every lane of a request is laid out with.
struct Common<'a> {
    /// The view's axis.
    main: &'a TimeAxis,
    /// The catalogue's tracks: an icon lane binds its renderer's inputs among them.
    tracks: &'a Tracks,
    r: &'a Request,
    width: &'a dyn Fn(&str) -> f64,
    flags: &'a FlagTable,
    value: &'a ValueAxisState,
    /// What a series lane may read per point.
    series: SeriesBudget,
}

/// What the worker keeps for laying lanes out, across requests.
struct Lanes<'a> {
    tracks: &'a Arc<Tracks>,
    axis: &'a mut Option<TimeAxis>,
    bins: &'a mut BTreeMap<TrackId, LayerBins>,
    glyphs: &'a mut Glyphs,
    ranges: &'a mut Vec<(RangeKey, ValueAxisState)>,
    own: &'a mut Vec<OwnAxis>,
    routes: &'a mut Routes,
    /// What the list may spend building bins.
    budget: u64,
    /// What a series lane may read per point.
    series: SeriesBudget,
    /// Time since the worker started.
    now: Duration,
}

/// Lays out every lane `r` asks for into `list`.
fn lay_out(store: &Store, ctx: &Context, readers: &mut Readers, lanes: Lanes<'_>, r: &Request, list: &mut DrawList) {
    let Lanes {
        tracks,
        axis,
        bins,
        glyphs,
        ranges,
        own,
        routes,
        budget,
        series,
        now,
    } = lanes;
    list.pending = false;
    list.jump = None;
    readers.pin(&r.edges, r.end, r.clock.key());
    if !Arc::ptr_eq(&list.tracks, tracks) {
        list.tracks = Arc::clone(tracks);
        list.lanes.retain(|t, _| tracks.get(*t).is_some());
        list.laid_over.retain(|t, _| tracks.get(*t).is_some());
        list.kinds.retain(|t, _| tracks.get(*t).is_some());
        list.iconable.retain(|t, _| tracks.get(*t).is_some());
        bins.retain(|t, _| tracks.get(*t).is_some());
    }
    convert::convert(store, (readers, tracks), (r.convert.as_ref(), r.clock.key()), &mut list.converted);
    convert::item_spans(store, (readers, tracks), &r.spans, &mut list.spans);
    for b in bins.values_mut() {
        b.caches.iter_mut().for_each(|c| c.set_now(now));
    }
    let Some(vp) = Viewport::new(r.along_px) else { return };
    let renewed = match axis {
        Some(a) => a.renew(&r.clock, r.window, vp, NO_SPANS, IdleMode::Folded).is_ok(),
        None => TimeAxis::new(&r.clock, r.window, vp, NO_SPANS, IdleMode::Folded).map(|a| *axis = Some(a)).is_ok(),
    };
    let Some(axis) = axis.as_ref().filter(|_| renewed) else { return };
    own_axes(store, readers, (tracks, r, vp), own, &mut list.clocks);
    glyphs.use_font(ctx, &r.font.0);
    let glyphs = RefCell::new(glyphs);
    let width = |text: &str| Glyphs::text(&glyphs, ctx, text);
    share_ranges(store, readers, tracks, &r.lanes, ranges);
    let mut budget = budget;
    let common = Common {
        main: axis,
        tracks,
        r,
        width: &width,
        flags: &FlagTable::default(),
        value: &ValueAxisState::default(),
        series,
    };
    list.lane_times.clear();
    for ask in &r.lanes {
        let Some(facts) = tracks.get(ask.track) else { continue };
        if !list.kinds.contains_key(&ask.track)
            && let Ok(d) = readers.described(store, facts.run)
            && let Some(def) = d.track_by_id(facts.id)
        {
            let kind = format!("{} · {}", eventfull_view::sheet::kind_name(def), eventfull_view::sheet::item_type_name(def));
            list.kinds.insert(ask.track, kind);
            list.iconable.insert(ask.track, IconTrack::drawable(def));
        }
        let started = Instant::now();
        let body = list.lanes.entry(ask.track).or_default();
        let value = ask.range.and_then(|k| ranges.iter().find(|(r, _)| *r == k)).map(|(_, v)| v);
        let lane = (facts, f64::from(ask.across_px), value);
        let on = match ask.clock {
            None => Ok(axis),
            Some(k) => own.iter().find(|o| o.key == k).and_then(|o| o.axis.as_ref()).ok_or(LaneError::NoClock),
        };
        // a lane of the view's group on another clock is drawn through its route to the view's clock
        let to = if ask.clock.is_none() { r.clock.key() } else { facts.clock };
        let map = routes.get(tracks.clock_graph(), facts.clock, to).map_err(LaneError::Route);
        let laid = on.and_then(|on| lay_out_lane(store, readers, (&common, on, map), (lane, ask), (body, &mut *bins, &mut budget)));
        list.lane_times.push((ask.track, started.elapsed()));
        list.laid_over.insert(ask.track, (r.window, r.along_px));
        match laid {
            Err(e) => *body = LaneBody::Failed(Arc::new(e)),
            Ok(()) => {
                list.pending |= match body {
                    LaneBody::Events(l) => l.bins_pending,
                    LaneBody::Packets(l) => l.events().bins_pending,
                    LaneBody::Series(_) | LaneBody::Icons(_) | LaneBody::Pictures(_) | LaneBody::Empty | LaneBody::Failed(_) => false,
                }
            }
        }
    }
    hover(store, (readers, tracks), r, &mut list.hovered);
    list.jump = jump(store, (readers, tracks), r);
    list.snapped = r.snap.map(|ask| (ask, snap(store, (readers, tracks), &r.clock, ask)));
    list.info.clear();
    for &t in &r.info {
        let Some(facts) = tracks.get(t) else { continue };
        list.info.push((t, sheet(store, readers, facts).map_err(|e| e.to_string())));
    }
    readers.sheets_done();
}

/// The sheet of `facts`' track: its definition and clock in the run of its facts, and what each of its runs holds.
fn sheet(store: &Store, readers: &mut Readers, facts: &TrackFacts) -> Result<Sheet, LaneError> {
    let described = readers.described(store, facts.run)?;
    let def = described.track_by_id(facts.id).ok_or(LaneError::NotReadable)?;
    let clock = described.clocks.values().find(|k| k.key() == facts.clock).ok_or(LaneError::NoClock)?;
    let runs = readers.figures(store, facts)?;
    let input = TrackSheetInput { facts, def, clock, record: described.run.as_ref(), runs: &runs };
    Ok(track_sheet(&input))
}

/// Fills `ranges` with the value range of each key `asks` share: the data of every series track of the key, merged.
/// A key's room is kept while the request asks for it; a track that does not open adds nothing.
fn share_ranges(store: &Store, readers: &mut Readers, tracks: &Tracks, asks: &[LaneAsk], ranges: &mut Vec<(RangeKey, ValueAxisState)>) {
    ranges.retain(|(k, _)| asks.iter().any(|a| a.range == Some(*k)));
    for (_, v) in ranges.iter_mut() {
        v.fitted.get_or_insert_with(Extents::default).clear();
    }
    for ask in asks {
        let (Some(key), Some(facts)) = (ask.range, tracks.get(ask.track)) else {
            continue;
        };
        let at = ranges.iter().position(|(k, _)| *k == key).unwrap_or_else(|| {
            ranges.push((key, ValueAxisState { fitted: Some(Extents::default()), ..ValueAxisState::default() }));
            ranges.len() - 1
        });
        if let (Ok(extents), Some((_, v))) = (readers.series_extents(store, facts), ranges.get_mut(at)) {
            v.fitted.get_or_insert_with(Extents::default).merge(extents);
        }
    }
}

/// Reads the items `ask` names into `out`, with their decoded lines; nothing when they do not read.
fn hover(store: &Store, (readers, tracks): (&mut Readers, &Tracks), r: &Request, out: &mut Hovered) {
    out.items.clear();
    out.shown.clear();
    out.tooltip.clear();
    out.ask.clone_from(&r.hover);
    let Some(ask) = &r.hover else { return };
    let Some(facts) = tracks.get(ask.track) else { return };
    let digits = r.lanes.iter().find(|a| a.track == ask.track).map_or(Digits::DEFAULT, |a| a.digits);
    let Ok(decoder) = readers.decoder(store, facts, &r.decoders.0).map(|d| d.with_digits(digits)) else {
        return;
    };
    let Ok(layers) = readers.reads(store, facts) else { return };
    let reads = EventLayers::Many(layers);
    let end = ask.ordinals.end.min(ask.ordinals.start.saturating_add(TOOLTIP_ITEMS_MAX as u64));
    // an item that does not read is left out of the list
    out.items.extend((ask.ordinals.start..end).filter_map(|o| reads.times(o).ok().flatten()));
    let lane = LaneDecoder::new(&decoder, reads);
    if lane.moves() {
        out.shown.extend(out.items.iter().map(|t| lane.shown_at(t.ordinal)));
    }
    // lines that do not read are left out; the items' times still show
    lane.tooltip(ask.ordinals.clone(), &mut out.tooltip).ok();
}

/// The sample or item start of `track` nearest `t` of `clock`, the view's; none when the track counts another clock,
/// has none or does not read (TL-156).
fn snap(store: &Store, (readers, tracks): (&mut Readers, &Tracks), clock: &Clock, (track, t, _): SnapAsk) -> Option<Tick> {
    let facts = tracks.get(track).filter(|f| f.clock == clock.key())?;
    readers.nearest(store, facts, t.0).ok().flatten()
}

/// Where the jumps of the lane `r` names go from its window; none when it names none or its window has no ticks.
fn jump(store: &Store, (readers, tracks): (&mut Readers, &Tracks), r: &Request) -> Option<Jump> {
    let track = r.jump?;
    let facts = tracks.get(track)?;
    let window = r.window.visible(&r.clock).ok()?;
    let ends = if facts.clock == r.clock.key() {
        readers.neighbours(store, facts, window).map_err(|e| e.to_string())
    } else {
        Err("the track counts another clock than the view's".to_owned())
    };
    Some(Jump { track, window: r.window, ends })
}

/// How far the run of `facts` is written on the track's clock as the request's frame read it: the live edge its
/// writer said ([Request::edges]), else the run's end the frame gives, which counts the view's clock and serves only
/// a lane on it (`main`).
fn run_end(readers: &Readers<'_>, c: &Common<'_>, (facts, main): (&TrackFacts, bool)) -> Option<Tick> {
    readers.edge(facts.run, facts.clock).or(c.r.end.filter(|_| main && facts.clock == c.r.clock.key()))
}

/// Lays out the lane of `facts`, `across_px` thick, into `body`; a series on the shared range `value` draws its
/// channels in one lane; an events track with time down draws packet rows where `ask` or its decoder says so. A series
/// on another clock than its axis' is drawn through `map`, its route to the axis' clock.
fn lay_out_lane(
    store: &Store,
    readers: &mut Readers,
    (c, axis, map): (&Common<'_>, &TimeAxis, Result<Option<&Arc<ClockMap>>, LaneError>),
    ((facts, across_px, value), ask): ((&TrackFacts, f64, Option<&ValueAxisState>), &LaneAsk),
    (body, bins, budget): (&mut LaneBody, &mut BTreeMap<TrackId, LayerBins>, &mut u64),
) -> Result<(), LaneError> {
    let described = readers.described(store, facts.run)?;
    let clock = described.clocks.values().find(|k| k.key() == facts.clock).ok_or(LaneError::NoClock)?;
    if ask.pictures {
        return lay_out_pictures((clock, map), ask.clock, body);
    }
    let def = described.track_by_id(facts.id);
    let states = def.is_some_and(|d| d.repeat.state().is_some());
    if ask.form == LaneForm::Icons && def.is_some_and(IconTrack::drawable) {
        return lay_out_icons(store, readers, (c, axis, clock), (facts, across_px, value), body);
    }
    match facts.kind {
        TrackShape::Events { .. } if c.r.orientation == Orientation::Vertical && packets(store, readers, (c, facts), ask.look)? => {
            lay_out_packets(store, readers, (c, axis, clock), (facts, across_px, ask.rows, ask.digits), (body, bins, budget))
        }
        TrackShape::Events { .. } if states => lay_out_states(store, readers, (c, axis, clock), (facts, across_px, ask.digits), body),
        TrackShape::Events { .. } => {
            lay_out_events(store, readers, (c, axis, clock), (facts, across_px, ask.time, ask.digits), (body, bins, budget))
        }
        TrackShape::Series { .. } => {
            if !matches!(body, LaneBody::Series(_)) {
                *body = LaneBody::Series(Box::default());
            }
            let LaneBody::Series(lane) = body else {
                unreachable!("set to a series lane above")
            };
            // the cursor and the pointer's tick count the view's clock, which a lane on a clock of its own cannot read
            let main = core::ptr::eq(axis, c.main);
            let cursor = c.r.cursor.filter(|_| main);
            let hover = c.r.pointed.filter(|(t, _)| main && *t == facts.id).map(|(_, tick)| tick);
            // the host's look of the track: its channels' names, unit, how they share the lane, its value scale
            let look = c.r.decoders.0.series_look(&facts.label);
            let input = SeriesLaneInput {
                budget: c.series,
                digits: ask.digits,
                digits_from: ask.digits_from,
                readout: ask.readout,
                width: ask.width,
                end: run_end(readers, c, (facts, main)),
                axis,
                clock,
                map: map?.map(|m| LaneMap { map: m, axis_clock: &c.r.clock }),
                orientation: c.r.orientation,
                across_px,
                channels: match (value, look.as_ref()) {
                    (Some(_), _) => Channels::Overlay,
                    (None, Some(l)) => l.channels,
                    (None, None) => Channels::Auto,
                },
                unit: look.as_ref().map_or(DisplayUnit::default(), |l| DisplayUnit::new(&l.unit, l.kind)),
                names: look.as_ref().map_or(&[], |l| l.names.as_slice()),
                value: value.or(look.as_ref().map(|l| &l.value)).unwrap_or(c.value),
                cursor,
                hover,
                wrap: look.as_ref().and_then(|l| l.wrap),
            };
            readers.series(store, facts, &input, lane)
        }
    }
}

/// Finds what a picture lane is tiled from on the UI thread, into `body` (TL-38): its track's `clock`, which its frames
/// count, the route `map` to the view's clock, and its group's `own` clock when it is laid out on that clock's axis.
fn lay_out_pictures(
    (clock, map): (&Clock, Result<Option<&Arc<ClockMap>>, LaneError>),
    own: Option<ClockKey>,
    body: &mut LaneBody,
) -> Result<(), LaneError> {
    let map = map?.cloned();
    match body {
        LaneBody::Pictures(p) => {
            if p.clock != *clock {
                p.clock.clone_from(clock);
            }
            p.map = map;
            p.own = own;
        }
        _ => *body = LaneBody::Pictures(Box::new(Pictured { clock: clock.clone(), map, own })),
    }
    Ok(())
}

/// Lays out the icon lane of `facts`, a series or a state track, `across_px` thick, into `body` (TL-162): its renderer
/// the one the request's decoders give it, a series on the shared range `value` read on that range.
fn lay_out_icons(
    store: &Store,
    readers: &mut Readers,
    (c, axis, clock): (&Common<'_>, &TimeAxis, &Clock),
    (facts, across_px, value): (&TrackFacts, f64, Option<&ValueAxisState>),
    body: &mut LaneBody,
) -> Result<(), LaneError> {
    if !matches!(body, LaneBody::Icons(_)) {
        *body = LaneBody::Icons(Box::default());
    }
    let LaneBody::Icons(lane) = body else {
        unreachable!("set to an icon lane above")
    };
    // the cursor counts the view's clock, which a lane on a clock of its own cannot read
    let main = core::ptr::eq(axis, c.main);
    let decoders = &c.r.decoders.0;
    let described = readers.described(store, facts.run)?;
    let def = described.track_by_id(facts.id).ok_or(LaneError::NotReadable)?;
    let mut track = icon_track(decoders, facts, IconTrack::of_def(def));
    if let Some(v) = value.and_then(|v| v.fitted.as_ref()).and_then(|e| e.whole()) {
        track.range = Some(v);
    }
    let renderer = Arc::clone(decoders.icon_renderer(&track));
    let inputs = bind_inputs(store, readers, (c.tracks, decoders), facts, renderer.inputs());
    track.inputs = inputs.iter().map(|(t, _)| t.clone()).collect();
    let cursor = c.r.cursor.filter(|_| main);
    let input = IconLaneInput {
        axis,
        clock,
        across_px,
        cursor,
        end: run_end(readers, c, (facts, main)),
        track: &track,
    };
    if matches!(facts.kind, TrackShape::Series { .. }) {
        readers.icons(store, facts, &input, lane)?;
    } else {
        read_states(store, readers, (facts, decoders), |layers, states| lane.layout_states(layers, &input, states))?;
    }
    for (k, (_, bound)) in inputs.iter().enumerate() {
        let Some(f) = bound.and_then(|id| c.tracks.get(id)) else { continue };
        let at = (cursor, run_end(readers, c, (f, main)));
        if matches!(f.kind, TrackShape::Series { .. }) {
            readers.icon_input(store, f, (k, at), lane)?;
        } else {
            read_states(store, readers, (f, decoders), |layers, states| lane.read_input_states(k, layers, at, states))?;
        }
    }
    if !lane.renderer.as_ref().is_some_and(|r| Arc::ptr_eq(r, &renderer)) {
        lane.renderer = Some(renderer);
    }
    Ok(())
}

/// What renderers know of `facts`' track: `base`, from its definition, with its label and its look's names, unit
/// and wrap.
fn icon_track(decoders: &Decoders, facts: &TrackFacts, base: IconTrack) -> IconTrack {
    let mut track = IconTrack { label: facts.label.clone(), ..base };
    if let Some(look) = decoders.series_look(&facts.label) {
        track.names.clone_from(&look.names);
        track.unit.clone_from(&look.unit);
        track.kind = look.kind;
        track.wrap = look.wrap;
    }
    track
}

/// Binds each of `keys`, a renderer's inputs, to a track that draws as icons on `facts`' clock, by label or by type,
/// one of `facts`' run first: what renderers know of it, and its id; an input with no such track is empty.
fn bind_inputs(
    store: &Store,
    readers: &mut Readers,
    (tracks, decoders): (&Tracks, &Arc<Decoders>),
    facts: &TrackFacts,
    keys: &[IconKey],
) -> Vec<(IconTrack, Option<TrackId>)> {
    if keys.is_empty() {
        return Vec::new();
    }
    let mut found: Vec<(IconTrack, Option<TrackId>)> = keys.iter().map(|_| (IconTrack::default(), None)).collect();
    let mut candidates: Vec<&TrackFacts> = tracks.facts().filter(|f| f.id != facts.id && f.clock == facts.clock).collect();
    // a track of the lane's own run before one of another
    candidates.sort_by_key(|f| f.run != facts.run);
    for f in candidates {
        let Ok(described) = readers.described(store, f.run) else { continue };
        let Some(def) = described.track_by_id(f.id).filter(|d| IconTrack::drawable(d)) else {
            continue;
        };
        let track = icon_track(decoders, f, IconTrack::of_def(def));
        for (key, slot) in keys.iter().zip(found.iter_mut()) {
            if slot.1.is_none() && track.is(key) {
                *slot = (track.clone(), Some(f.id));
            }
        }
    }
    found
}

/// Reads the state track of `facts` through `read`, its labels and categories from its decoder in `decoders`.
fn read_states(
    store: &Store,
    readers: &mut Readers,
    (facts, decoders): (&TrackFacts, &Arc<Decoders>),
    read: impl FnOnce(EventLayers<'_, '_>, IconStates<'_>) -> Result<(), eventfull_store::StoreError>,
) -> Result<(), LaneError> {
    let decoder = readers.decoder(store, facts, decoders)?;
    let reads = readers.reads(store, facts)?;
    let lane_decoder = LaneDecoder::new(&decoder, reads);
    let look = |o: u64, f: u32, out: &mut eventfull_view::Texts| lane_decoder.look(o, f, out);
    let registered = decoder.kind() == DecoderKind::Registered;
    let category = |o: u64| lane_decoder.category(o).ok().flatten().filter(|_| registered);
    read(EventLayers::Many(reads), IconStates { look: &look, category: &category }).map_err(LaneError::from)
}

/// Whether the events track `facts` draws packet rows: as `look` says, by its decoder when automatic.
fn packets(store: &Store, readers: &mut Readers, (c, facts): (&Common<'_>, &TrackFacts), look: LaneLook) -> Result<bool, LaneError> {
    Ok(match look {
        LaneLook::Packets => true,
        LaneLook::Glyphs => false,
        LaneLook::Auto | LaneLook::Unknown(_) => readers.decoder(store, facts, &c.r.decoders.0)?.packets(),
    })
}

/// Lays out the packet lane of the events track `facts`, `across_px` wide, its rows merged by `rows`, its fields'
/// floats to `digits`, into `body`.
fn lay_out_packets(
    store: &Store,
    readers: &mut Readers,
    (c, axis, clock): (&Common<'_>, &TimeAxis, &Clock),
    (facts, across_px, rows, digits): (&TrackFacts, f64, RowRule, Digits),
    (body, bins, budget): (&mut LaneBody, &mut BTreeMap<TrackId, LayerBins>, &mut u64),
) -> Result<(), LaneError> {
    if !matches!(body, LaneBody::Packets(_)) {
        *body = LaneBody::Packets(Box::default());
    }
    let LaneBody::Packets(lane) = body else {
        unreachable!("set to a packet lane above")
    };
    let decoder = readers.decoder(store, facts, &c.r.decoders.0)?.with_digits(digits);
    let runs = bins.entry(facts.id).or_default().sync(readers.layer_runs(facts), (&c.r.decoders.0, digits));
    let reads = readers.reads(store, facts)?;
    let input = PacketLaneInput {
        axis,
        clock,
        across_px,
        flags: c.flags,
        scale: CountScale::default(),
        rows,
        width: c.width,
        selected: c.r.selected.filter(|(t, _)| *t == facts.id).map(|(_, o)| o),
    };
    let caches = bins.entry(facts.id).or_default().caches(runs, *budget);
    let laid = eventfull_view::packets::layout_layers_into(reads, &input, &decoder, caches, lane);
    *budget = budget.saturating_sub(caches.iter().map(BinCache::spent).sum());
    laid?;
    if decoder.kind() == DecoderKind::Registered {
        // a row's id colour from its payload where its flags give none (TL-40)
        let looks = bins.entry(facts.id).or_default().take_looks();
        let lane_decoder = LaneDecoder::new(&decoder, reads).with_looks(&looks);
        for r in lane.rows.iter_mut().filter(|r| r.category.is_none()) {
            r.category = lane_decoder.category(r.ordinal).ok().flatten();
        }
        bins.entry(facts.id).or_default().looks = looks;
    }
    Ok(())
}

/// Lays out the glyph lane of the events track `facts`, `across_px` thick, into `body`, each item alone drawn where
/// `time` says, its labels' floats to `digits`.
fn lay_out_events(
    store: &Store,
    readers: &mut Readers,
    (c, axis, clock): (&Common<'_>, &TimeAxis, &Clock),
    (facts, across_px, time, digits): (&TrackFacts, f64, ItemTime, Digits),
    (body, bins, budget): (&mut LaneBody, &mut BTreeMap<TrackId, LayerBins>, &mut u64),
) -> Result<(), LaneError> {
    if !matches!(body, LaneBody::Events(_)) {
        *body = LaneBody::Events(Box::default());
    }
    let LaneBody::Events(lane) = body else {
        unreachable!("set to an event lane above")
    };
    let decoder = readers.decoder(store, facts, &c.r.decoders.0)?.with_digits(digits);
    let runs = bins.entry(facts.id).or_default().sync(readers.layer_runs(facts), (&c.r.decoders.0, digits));
    let reads = readers.reads(store, facts)?;
    // the lane's kept looks, out of its bins while the bins' caches are lent to the layout
    let looks = bins.entry(facts.id).or_default().take_looks();
    let lane_decoder = LaneDecoder::new(&decoder, reads).with_looks(&looks);
    let look = |o: u64, f: u32, out: &mut eventfull_view::Texts| lane_decoder.look(o, f, out);
    let shown_at = |o: u64| lane_decoder.shown_at(o);
    let moved = time == ItemTime::Shown && lane_decoder.moves();
    let input = EventLaneInput {
        axis,
        clock,
        orientation: c.r.orientation,
        across_px,
        flags: c.flags,
        glyph: GroupGlyph::default(),
        scale: CountScale::default(),
        labels: c.r.labels,
        width: c.width,
        line_px: c.r.font.1,
        look: &look,
        shown_at: moved.then_some(&shown_at as &dyn Fn(u64) -> Option<Tick>),
        explain: false,
    };
    let caches = bins.entry(facts.id).or_default().caches(runs, *budget);
    let laid = eventfull_view::events::layout_layers_into(reads, &input, caches, lane);
    *budget = budget.saturating_sub(caches.iter().map(BinCache::spent).sum());
    if laid.is_ok() {
        lane.moves = lane_decoder.moves();
        if decoder.kind() == DecoderKind::Registered {
            // a lone item's category from its payload where its flags give none (TL-40)
            for m in lane.marks.iter_mut().filter(|m| m.count == 1 && m.category.is_none()) {
                m.category = lane_decoder.category(m.ordinals.start).ok().flatten();
            }
        }
    }
    bins.entry(facts.id).or_default().looks = looks;
    laid?;
    Ok(())
}

/// Lays out the lane of the state events track `facts`, `across_px` thick, into `body`: each state a band to the next
/// state's start within the stretch its run owns, the last of a stretch reaching the track's end to the run's end on
/// the view's axis (TL-46, TL-180); its labels' floats to `digits`.
fn lay_out_states(
    store: &Store,
    readers: &mut Readers,
    (c, axis, clock): (&Common<'_>, &TimeAxis, &Clock),
    (facts, across_px, digits): (&TrackFacts, f64, Digits),
    body: &mut LaneBody,
) -> Result<(), LaneError> {
    if !matches!(body, LaneBody::Events(_)) {
        *body = LaneBody::Events(Box::default());
    }
    let LaneBody::Events(lane) = body else {
        unreachable!("set to an event lane above")
    };
    let decoder = readers.decoder(store, facts, &c.r.decoders.0)?.with_digits(digits);
    let end = run_end(readers, c, (facts, core::ptr::eq(axis, c.main)));
    let reads = readers.reads(store, facts)?;
    let lane_decoder = LaneDecoder::new(&decoder, reads);
    let look = |o: u64, f: u32, out: &mut eventfull_view::Texts| lane_decoder.look(o, f, out);
    let registered = decoder.kind() == DecoderKind::Registered;
    // a state's category from its payload where its decoder gives one (TL-40)
    let category = |o: u64| lane_decoder.category(o).ok().flatten().filter(|_| registered);
    let input = StateLaneInput {
        axis,
        clock,
        across_px,
        labels: c.r.labels,
        width: c.width,
        line_px: c.r.font.1,
        look: &look,
        category: &category,
        end,
    };
    eventfull_view::events::layout_states_into(EventLayers::Many(reads), &input, lane)?;
    Ok(())
}

/// An events lane's bins: a cache per layer, each with the run it serves; and its items' looks, kept while its
/// layers keep their runs and the decoders stay the same.
#[derive(Default)]
pub(crate) struct LayerBins {
    runs: Vec<RunId>,
    caches: Vec<BinCache>,
    looks: RefCell<ItemLooks>,
    /// The decoders the looks were decoded by.
    decoders: Weak<Decoders>,
    /// The digits the looks' floats were written to.
    digits: Digits,
}

impl LayerBins {
    /// Takes the runs of the lane's layers, in order, and the decoders of the request with the lane's digits: a cache
    /// whose layer's run changed is emptied, one per layer kept; the looks are let go when any layer's run, the
    /// decoders or the digits changed. Answers how many layers there are.
    fn sync(&mut self, runs: impl Iterator<Item = RunId>, (decoders, digits): (&Arc<Decoders>, Digits)) -> usize {
        let mut n = 0;
        let mut changed = !std::ptr::eq(self.decoders.as_ptr(), Arc::as_ptr(decoders)) || self.digits != digits;
        for run in runs {
            match self.runs.get_mut(n) {
                Some(r) if *r == run => {}
                Some(r) => {
                    *r = run;
                    changed = true;
                    if let Some(c) = self.caches.get_mut(n) {
                        c.clear();
                    }
                }
                None => {
                    self.runs.push(run);
                    self.caches.push(BinCache::default());
                }
            }
            n += 1;
        }
        changed |= self.runs.len() != n;
        self.runs.truncate(n);
        self.caches.truncate(n);
        if changed {
            self.looks.get_mut().clear();
            self.decoders = Arc::downgrade(decoders);
            self.digits = digits;
        }
        n
    }

    /// The lane's kept looks, taken out to be lent to a layout beside its caches; put back after.
    fn take_looks(&mut self) -> RefCell<ItemLooks> {
        std::mem::take(&mut self.looks)
    }

    /// The caches of the first `n` layers, each allowed to spend `budget` building bins; a layout spends it once over
    /// them all.
    fn caches(&mut self, n: usize, budget: u64) -> &mut [BinCache] {
        let caches = self.caches.get_mut(..n).unwrap_or_default();
        for c in caches.iter_mut() {
            c.set_budget(Some(budget));
        }
        caches
    }
}

/// A lane group on a clock without a map to the view's, as the worker keeps it (TL-23).
struct OwnAxis {
    key: ClockKey,
    /// Its first item, once found: the tick at the run's start on the view's axis.
    origin: Option<Tick>,
    /// Its axis for the request served last, kept for its room.
    axis: Option<TimeAxis>,
}

/// Lays out the axis of each lane group `r` asks for on a clock of its own into `own`, and lists their windows in `out`.
///
/// A group's window has the view's span and its offset in seconds from the run's start, counted from the group's own
/// origin: its first item. A group whose clock no run defines, or whose window does not form, lays out no axis; its
/// lanes fail with [LaneError::NoClock].
fn own_axes(
    store: &Store,
    readers: &mut Readers,
    (tracks, r, vp): (&Tracks, &Request, Viewport),
    own: &mut Vec<OwnAxis>,
    out: &mut Vec<OwnClock>,
) {
    own.retain(|o| r.lanes.iter().any(|a| a.clock == Some(o.key)));
    out.retain(|c| own.iter().any(|o| o.key == c.clock.key()));
    let main_off = r.origin.and_then(|t| r.window.seconds_of(&r.clock, t).ok()).unwrap_or(0.0);
    for ask in &r.lanes {
        let Some(key) = ask.clock else { continue };
        let at = own.iter().position(|o| o.key == key).unwrap_or_else(|| {
            own.push(OwnAxis { key, origin: None, axis: None });
            own.len() - 1
        });
        let Some(o) = own.get_mut(at) else { continue };
        if o.origin.is_none() {
            o.origin = first_tick(store, readers, tracks, (&r.lanes, key));
        }
        let Some(facts) = tracks.get(ask.track) else { continue };
        let Ok(described) = readers.described(store, facts.run) else {
            continue;
        };
        let Some(clock) = described.clocks.values().find(|k| k.key() == key) else {
            continue;
        };
        let anchor = AxisAnchor::new(key, o.origin.unwrap_or(Tick(0)));
        let Ok(window) = Window::new(anchor, r.window.start_s() - main_off, r.window.span_s()) else {
            o.axis = None;
            continue;
        };
        let renewed = match &mut o.axis {
            Some(a) => a.renew(clock, window, vp, NO_SPANS, IdleMode::Folded).is_ok(),
            None => TimeAxis::new(clock, window, vp, NO_SPANS, IdleMode::Folded).map(|a| o.axis = Some(a)).is_ok(),
        };
        if !renewed {
            o.axis = None;
        }
        match out.iter_mut().find(|c| c.clock.key() == key) {
            Some(c) => {
                if c.clock != *clock {
                    c.clock.clone_from(clock);
                }
                c.window = window;
            }
            None => out.push(OwnClock { clock: clock.clone(), window }),
        }
    }
}

/// The earliest first item of the tracks `asks` lay out on clock `key`; none while none holds an item.
fn first_tick(store: &Store, readers: &mut Readers, tracks: &Tracks, (asks, key): (&[LaneAsk], ClockKey)) -> Option<Tick> {
    let mut first: Option<i64> = None;
    for ask in asks.iter().filter(|a| a.clock == Some(key)) {
        let Some(facts) = tracks.get(ask.track) else { continue };
        let t = match facts.kind {
            TrackShape::Events { .. } => readers.reads(store, facts).ok().and_then(|l| EventLayers::Many(l).first_start().ok().flatten()),
            TrackShape::Series { .. } => readers.series_first(store, facts),
        };
        if let Some(t) = t {
            first = Some(first.map_or(t, |f| f.min(t)));
        }
    }
    first.map(Tick)
}
