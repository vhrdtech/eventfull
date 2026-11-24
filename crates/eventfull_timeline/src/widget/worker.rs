//! The worker thread of a timeline: it follows the store, keeps the track catalogue and lays out the lanes a frame
//! asks for into a draw list, while the UI thread draws the last list it finished.
//!
//! Two draw lists take turns: the UI thread draws one while the worker fills the other, and each returns to the other
//! side through the exchange, so a warm frame allocates nothing on either thread.

use std::collections::BTreeMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;

use egui::{Context, FontId};
use eventfull_core::TrackId;
use eventfull_store::{Catalogue, Store, TrackFacts, TrackShape, Tracks};
use eventfull_time::Clock;
use eventfull_view::events::{CountScale, EventLane, EventLaneInput, FlagTable, GroupGlyph};
use eventfull_view::series::{Channels, SeriesLane, SeriesLaneInput, ValueAxisState};
use eventfull_view::{IdleMode, NO_SPANS, Orientation, TimeAxis, Viewport, Window};

use super::reads::{LaneError, Readers};

/// One lane a frame asks for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct LaneAsk {
    /// The track.
    pub track: TrackId,
    /// The lane body's thickness across the axis, in points.
    pub across_px: f32,
}

/// What a frame asks the worker to lay out.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Request {
    /// The view's reference clock.
    pub clock: Clock,
    /// The view's window.
    pub window: Window,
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
}

impl Request {
    /// Makes this `other`, keeping its room: a warm copy allocates nothing.
    fn copy_from(&mut self, other: &Self) {
        if self.clock != other.clock {
            self.clock.clone_from(&other.clock);
        }
        self.window = other.window;
        self.along_px = other.along_px;
        self.orientation = other.orientation;
        self.cursor = other.cursor;
        self.labels = other.labels;
        if self.font != other.font {
            self.font.clone_from(&other.font);
        }
        self.lanes.clone_from(&other.lanes);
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
}

impl DrawList {
    fn new(tracks: Arc<Tracks>) -> Self {
        Self { answered: 0, tracks, lanes: BTreeMap::new() }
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
    pub(crate) fn start(store: Arc<Store>, ctx: Context, first: Option<fn()>) -> std::io::Result<Self> {
        let shared = Arc::new(Shared {
            exchange: Mutex::new(Exchange {
                request: None,
                store_changed: true,
                stop: false,
                ready: None,
                spare: None,
            }),
            wake: Condvar::new(),
            ready: Condvar::new(),
        });
        let s = Arc::clone(&shared);
        let thread = std::thread::Builder::new().name("eventfull-timeline".to_owned()).spawn(move || {
            if let Some(f) = first {
                f();
            }
            run(&store, &ctx, &s);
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

    /// Swaps `shown` for the newest finished list, if there is one, and hands the old one back to be filled.
    pub(crate) fn take(&self, shown: &mut DrawList) -> bool {
        let mut x = self.shared.lock();
        let Some(ready) = x.ready.take() else { return false };
        let old = core::mem::replace(shown, ready);
        x.spare = Some(old);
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

/// The worker's loop: wait for a request or a store change, lay out, hand the list over.
fn run(store: &Store, ctx: &Context, shared: &Arc<Shared>) {
    let mut sub = store.subscribe();
    let woken = Arc::clone(shared);
    sub.on_change(move || {
        woken.lock().store_changed = true;
        woken.wake.notify_one();
    });
    let mut catalogue = Catalogue::new();
    let mut readers = Readers::default();
    let mut request: Option<(u64, Request)> = None;
    let mut next = Some(DrawList::new(Arc::clone(catalogue.tracks())));
    let mut done = 0;
    loop {
        let changed = {
            let mut x = shared.lock();
            loop {
                if x.stop {
                    return;
                }
                if next.is_none() {
                    next = x.spare.take();
                }
                let asked = x.request.as_ref().is_some_and(|(n, _)| *n != done);
                if next.is_some() && (asked || x.store_changed) {
                    break;
                }
                x = shared.wake.wait(x).expect("no panic holds the timeline's exchange");
            }
            if let Some((n, r)) = &x.request {
                match &mut request {
                    Some((m, q)) => {
                        *m = *n;
                        q.copy_from(r);
                    }
                    None => request = Some((*n, r.clone())),
                }
            }
            core::mem::take(&mut x.store_changed)
        };
        if changed {
            let changes = sub.take();
            readers.changed(&changes);
            // a failed snapshot leaves the catalogue as it was; the next change tries again
            if catalogue.refresh(store, &changes).unwrap_or(false) {
                readers.retain(catalogue.tracks());
            }
        }
        let Some(mut list) = next.take() else { continue };
        if let Some((n, r)) = &request {
            lay_out(store, ctx, (&mut readers, catalogue.tracks()), r, &mut list);
            list.answered = *n;
            done = *n;
        } else if !Arc::ptr_eq(&list.tracks, catalogue.tracks()) {
            list.tracks = Arc::clone(catalogue.tracks());
        }
        shared.lock().ready = Some(list);
        shared.ready.notify_all();
        ctx.request_repaint();
    }
}

/// What every lane of a request is laid out with.
struct Common<'a> {
    axis: &'a TimeAxis,
    r: &'a Request,
    width: &'a dyn Fn(&str) -> f64,
    flags: &'a FlagTable,
    value: &'a ValueAxisState,
}

/// Lays out every lane `r` asks for into `list`.
fn lay_out(store: &Store, ctx: &Context, (readers, tracks): (&mut Readers, &Arc<Tracks>), r: &Request, list: &mut DrawList) {
    if !Arc::ptr_eq(&list.tracks, tracks) {
        list.tracks = Arc::clone(tracks);
        list.lanes.retain(|t, _| tracks.get(*t).is_some());
    }
    let axis = Viewport::new(r.along_px).and_then(|vp| TimeAxis::new(&r.clock, r.window, vp, NO_SPANS, IdleMode::Folded).ok());
    let Some(axis) = axis else { return };
    let font = &r.font.0;
    let width = |text: &str| ctx.fonts_mut(|f| text.chars().map(|c| f64::from(f.glyph_width(font, c))).sum());
    let common = Common {
        axis: &axis,
        r,
        width: &width,
        flags: &FlagTable::default(),
        value: &ValueAxisState::default(),
    };
    for ask in &r.lanes {
        let Some(facts) = tracks.get(ask.track) else { continue };
        let body = list.lanes.entry(ask.track).or_default();
        if let Err(e) = lay_out_lane(store, readers, &common, (facts, f64::from(ask.across_px)), body) {
            *body = LaneBody::Failed(Arc::new(e));
        }
    }
}

/// Lays out the lane of `facts`, `across_px` thick, into `body`.
fn lay_out_lane(
    store: &Store,
    readers: &mut Readers,
    c: &Common<'_>,
    (facts, across_px): (&TrackFacts, f64),
    body: &mut LaneBody,
) -> Result<(), LaneError> {
    let described = readers.described(store, facts.run)?;
    let clock = described.clocks.values().find(|k| k.key() == facts.clock).ok_or(LaneError::NoClock)?;
    match facts.kind {
        TrackShape::Events { .. } => {
            if !matches!(body, LaneBody::Events(_)) {
                *body = LaneBody::Events(Box::default());
            }
            let LaneBody::Events(lane) = body else {
                unreachable!("set to an event lane above")
            };
            let look = |_: u64, _: u32, _: &mut eventfull_view::Texts| {};
            let input = EventLaneInput {
                axis: c.axis,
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
                explain: false,
            };
            readers.events(store, facts, &input, lane)
        }
        TrackShape::Series { .. } => {
            if !matches!(body, LaneBody::Series(_)) {
                *body = LaneBody::Series(Box::default());
            }
            let LaneBody::Series(lane) = body else {
                unreachable!("set to a series lane above")
            };
            let input = SeriesLaneInput {
                axis: c.axis,
                clock,
                orientation: c.r.orientation,
                across_px,
                channels: Channels::Auto,
                unit: "",
                value: c.value,
                cursor: c.r.cursor,
            };
            readers.series(store, facts, &input, lane)
        }
    }
}
