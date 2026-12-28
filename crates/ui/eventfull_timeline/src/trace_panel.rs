//! The app's own trace as a timeline beside its data (TL-382): what the app did, live, on the lanes of its threads.
//!
//! logweaver's writer records the app's marks into a run of a store of its own, a lane per thread and nesting depth and
//! a series per system reading. A [TracePanel] shows that store: its lanes in groups by the tracks' dimensions, time
//! counted from the trace's start, the newest [FOLLOWED] in view until the person pans. The host starts and stops the
//! writer, gives the decoders that name the marks, and draws the panel where it likes; this crate knows the tracks'
//! dimensions alone and depends on no writer.
//!
//! The panel's own work leaves no marks, on whatever thread: a trace that showed itself would never rest.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use egui::{Rect, Ui};
use eventfull_core::{RunId, TrackId};
use eventfull_store::{Store, StoreError, TrackFacts};
use eventfull_time::{AxisAnchor, ClockKey, FloatSecs, Tick, TickSpan};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::decode::Decoders;
use eventfull_view::ruler::{OffsetReference, RulerStyle};
use eventfull_view::{GroupDefOwned, LanePlaceOwned, LayoutOwned, ViewState, Window, WindowError};

use crate::surface::SurfaceProvider;
use crate::theme::Theme;
use crate::widget::{Frame, Timeline, TimelineOptions, TimelineResponse};

/// The time in view at first, its end the newest.
pub const FOLLOWED: FloatSecs = FloatSecs::of(10.0);

/// The dimension that names a lane's thread.
const THREAD: &str = "thread";
/// The dimension that numbers a thread's lanes: how many spans were open around a lane's marks.
const DEPTH: &str = "depth";
/// The dimension of a series of a system reading.
const SYSTEM: &str = "group";
/// What the names of threads that read input devices begin with. egui hands a window's input over on the thread that
/// draws, so its marks lie on that thread's lanes.
const INPUT_THREADS: [&str; 1] = ["input"];
/// What the names of the store's and the tape's threads begin with.
const STORE_THREADS: [&str; 3] = ["eventfull-open", "eventfull-follow", "ww_tape"];

/// A group of the trace's lanes, in the order shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum TraceGroup {
    /// The thread that draws the app's frames.
    Frames,
    /// Threads that read input devices.
    Input,
    /// Threads of the store and of the tape under it.
    Store,
    /// Every other thread: a pool's, a player's; and the spans that belong to none.
    Workers,
    /// What the system says of the process: processor, memory, disk, network, GPU.
    System,
}

impl TraceGroup {
    /// Every group, in the order shown.
    pub const ALL: [Self; 5] = [Self::Frames, Self::Input, Self::Store, Self::Workers, Self::System];

    /// Its name over its lanes.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Frames => "Frames",
            Self::Input => "Input",
            Self::Store => "Store",
            Self::Workers => "Workers",
            Self::System => "System",
        }
    }

    /// The group of the track of `facts` in the trace of an app that draws on `frame_thread`; None for a track of the
    /// writer's own, such as its callsites, which is no lane of the trace.
    fn of(facts: &TrackFacts, frame_thread: &str) -> Option<Self> {
        let begins = |thread: &str, names: &[&str]| names.iter().any(|n| thread.starts_with(n));
        match dimension(facts, THREAD) {
            Some(thread) if thread == frame_thread => Some(Self::Frames),
            Some(thread) if begins(thread, &INPUT_THREADS) => Some(Self::Input),
            Some(thread) if begins(thread, &STORE_THREADS) => Some(Self::Store),
            Some(_) => Some(Self::Workers),
            None => dimension(facts, SYSTEM).map(|_| Self::System),
        }
    }
}

fn dimension<'f>(facts: &'f TrackFacts, name: &str) -> Option<&'f str> {
    facts.dimensions.iter().find(|(n, _)| n == name).map(|(_, value)| value.as_str())
}

/// The trace a panel shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trace {
    /// The run the marks are written into.
    pub run: RunId,
    /// The clock its lanes count, which the panel's axis shows.
    pub clock: ClockKey,
    /// When the trace started, on that clock: times count from here.
    pub started: Tick,
    /// The UTC of the clock's tick 0, in nanoseconds since the Unix epoch, where the host knows it: the ruler then says
    /// the time of day beside the time from the start.
    pub wall_zero: Option<Tick>,
    /// The name of the thread that draws the app's frames, as the lanes' dimension says it.
    pub frame_thread: String,
}

/// Why a [TracePanel] cannot show a trace.
#[derive(Debug)]
#[non_exhaustive]
pub enum TraceError {
    /// The run's definitions do not read.
    Store(StoreError),
    /// The run defines no such clock.
    NoClock(ClockKey),
    /// The clock cannot show the newest stretch.
    Window(WindowError),
}

impl std::fmt::Display for TraceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Store(_) => write!(f, "the trace's run does not read"),
            Self::NoClock(key) => write!(f, "the trace's run has no clock {:#x}", key.0),
            Self::Window(_) => write!(f, "the trace's clock cannot show its newest stretch"),
        }
    }
}

impl std::error::Error for TraceError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Store(e) => Some(e),
            Self::Window(e) => Some(e),
            Self::NoClock(_) => None,
        }
    }
}

impl From<StoreError> for TraceError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

impl From<WindowError> for TraceError {
    fn from(e: WindowError) -> Self {
        Self::Window(e)
    }
}

/// The app's own trace, live, on a timeline of its own: keep it between frames.
pub struct TracePanel {
    trace: Trace,
    store: Arc<Store>,
    timeline: Timeline,
    view: ViewState,
    layout: LayoutOwned,
    /// The newest time stays in view.
    follow: bool,
    /// The tracks placed so far, each once: where a person moved a lane, it stays.
    placed: BTreeSet<TrackId>,
    /// The version of the track list placed last.
    version: Option<u64>,
}

impl std::fmt::Debug for TracePanel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TracePanel")
            .field("trace", &self.trace)
            .field("follow", &self.follow)
            .field("placed", &self.placed.len())
            .finish_non_exhaustive()
    }
}

impl TracePanel {
    /// The panel of `trace`, whose run `store` holds, its marks named by `decoders`.
    ///
    /// # Errors
    ///
    /// The run's definitions do not read or lack the trace's clock.
    pub fn new(store: Arc<Store>, trace: Trace, decoders: Arc<Decoders>, ctx: &egui::Context) -> Result<Self, TraceError> {
        let described = store.described(trace.run)?;
        let clock = described.clocks.values().find(|c| c.key() == trace.clock);
        let clock = clock.ok_or(TraceError::NoClock(trace.clock))?.clone();
        let mut view = ViewState::new(clock, newest(trace.clock, trace.started, FOLLOWED)?)?;
        view.set_wall_zero(trace.wall_zero);
        view.set_offset_reference(OffsetReference::Pinned(trace.started));
        let mut timeline =
            Timeline::with_options(Arc::clone(&store), ctx, &view, TimelineOptions { untraced: true, ..TimelineOptions::default() });
        timeline.set_decoders(decoders);
        // a trace has nothing to play
        timeline.set_transport_keys(false);
        let mut layout = LayoutOwned::new("trace");
        layout.ruler_style = RulerStyle::Compact;
        layout.groups = TraceGroup::ALL
            .into_iter()
            .map(|g| GroupDefOwned {
                name: g.name().to_owned(),
                members: Vec::new(),
                views: Vec::new(),
            })
            .collect();
        Ok(Self {
            trace,
            store,
            timeline,
            view,
            layout,
            follow: true,
            placed: BTreeSet::new(),
            version: None,
        })
    }

    /// The trace shown.
    pub fn trace(&self) -> &Trace {
        &self.trace
    }

    /// The store that holds the trace's run.
    pub fn store(&self) -> &Arc<Store> {
        &self.store
    }

    /// Whether the newest time stays in view. A pan ends it.
    pub fn follows(&self) -> bool {
        self.follow
    }

    /// Keeps the newest time in view from the next frame on, or lets the view stand.
    pub fn set_follow(&mut self, on: bool) {
        self.follow = on;
    }

    /// The timeline that shows the trace.
    pub fn timeline(&self) -> &Timeline {
        &self.timeline
    }

    /// What of the trace is in view.
    pub fn view(&self) -> &ViewState {
        &self.view
    }

    /// The lanes' groups, sizes and looks, as the person left them.
    pub fn layout(&self) -> &LayoutOwned {
        &self.layout
    }

    /// Shows the trace in `rect`, `now` its clock's tick now, the lanes' bodies drawn by `provider`.
    ///
    /// Drawn again when the store tells of new marks: the host asks for no frames of its own.
    ///
    /// # Errors
    ///
    /// A window the view refuses to pan or zoom to.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        theme: &Theme,
        now: Tick,
        provider: Option<&mut dyn SurfaceProvider>,
    ) -> Result<TimelineResponse, WindowError> {
        if self.follow {
            self.view.set_window(newest(self.trace.clock, now, self.view.window().span())?)?;
        }
        let before = self.view.window();
        let at_the_top = self.timeline.lane_scroll() <= 0.0;
        let frame = Frame {
            title: "trace",
            clock_name: "host",
            markers: &[],
            run: TickSpan::new(self.trace.started, now),
            narrow_ruler: NarrowRuler::AsSet,
        };
        let shown = self.timeline.show(ui, rect, theme, &mut self.view, &mut self.layout, &frame, provider)?;
        let after = self.view.window();
        // a zoom changes how much of the newest is in view, a pan alone leaves it
        if after != before && after.span().get() == before.span().get() {
            self.follow = false;
        }
        if self.place() {
            // the timeline keeps the first lane in view where it was: a frame's lanes that come after others would stand above
            if at_the_top {
                self.timeline.scroll_to_start();
            }
            // the lanes that came stand outside their groups in this pass: draw it again, with them inside
            ui.ctx().request_discard("the trace has new lanes");
        }
        Ok(shown)
    }

    /// Puts each track not seen before into its group, and the writer's own among the hidden; whether any came.
    fn place(&mut self) -> bool {
        let tracks = self.timeline.tracks();
        if self.version == Some(tracks.version()) {
            return false;
        }
        self.version = Some(tracks.version());
        let facts: BTreeMap<TrackId, &TrackFacts> = tracks.facts().map(|f| (f.id, f)).collect();
        let mut came = false;
        for (&id, f) in &facts {
            if !self.placed.insert(id) {
                continue;
            }
            came = true;
            let Some(group) = TraceGroup::of(f, &self.trace.frame_thread) else {
                self.layout.lane_mut(id).hidden = true;
                continue;
            };
            if let Some(g) = self.layout.groups.iter_mut().find(|g| g.name == group.name()) {
                g.members.push(id);
            }
            // before the first lane of its group that comes after it, so that lanes a person moved stay where they are
            let after = |p: &LanePlaceOwned| {
                let other = facts.get(&p.track).filter(|o| TraceGroup::of(o, &self.trace.frame_thread) == Some(group));
                other.is_some_and(|o| in_order(o, f) == Ordering::Greater)
            };
            let at = self.layout.order.iter().position(after).unwrap_or(self.layout.order.len());
            self.layout.order.insert(at, LanePlaceOwned { track: id, project: None, group: None });
        }
        came
    }
}

/// Two lanes of a group in order: by thread, a thread's by depth, the system's by reading.
fn in_order(a: &TrackFacts, b: &TrackFacts) -> Ordering {
    let depth = |f: &TrackFacts| dimension(f, DEPTH).and_then(|d| d.parse::<u32>().ok());
    let key = |f: &TrackFacts| (dimension(f, THREAD).or(dimension(f, SYSTEM)).map(str::to_owned), depth(f));
    key(a).cmp(&key(b)).then_with(|| a.label.cmp(&b.label))
}

/// The window of `span` that ends at `now` on `clock`.
fn newest(clock: ClockKey, now: Tick, span: FloatSecs) -> Result<Window, WindowError> {
    Window::new(AxisAnchor::new(clock, now), FloatSecs::of(-span.get()), span)
}
