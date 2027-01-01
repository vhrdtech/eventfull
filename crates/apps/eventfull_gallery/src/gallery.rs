//! The gallery's frame: the switches, the page list, and the chosen page.

use egui::{CentralPanel, Context, Frame, Panel, RichText, ScrollArea, Ui};
use eventfull_timeline::theme::{self, Mode, Theme};
use serde::{Deserialize, Serialize};
use ve_basics::{build_info, build_info_label};

use crate::frames::{self, FrameSecs, FrameTimes};
use crate::registry::{FrameReport, Page, PageEntry, PerfRun, entries};
use crate::trace::{self, TraceState};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use egui_wgpu::RenderState;
use eventfull_core::{ProducerOwned, RunRecordOwned, TrackId};
use eventfull_gpu::{GpuLanes, GpuPictures, NoWgpu};
use eventfull_selfperf::host::{Host, SystemHost};
use eventfull_selfperf::{LaneCost, SelfPerf};
use eventfull_store::{CloseAs, MemoryBound, RunFile, RunOptions};
use eventfull_time::{FloatSecs, Tick};
use eventfull_timeline::cut::Cut;
use eventfull_timeline::input::set_input_map;
use eventfull_timeline::surface::{Body, Layer, Spotlight, Surface, SurfaceProvider, paint_lane};
use eventfull_view::events::Focus;
use eventfull_view::{InputMap, WheelPreset};
use ww_version::{FullVersionOwned, VersionOwned};

/// Light or dark, as the theme switch shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ThemeChoice {
    /// The light tokens.
    #[default]
    Light,
    /// The dark tokens.
    Dark,
}

impl ThemeChoice {
    /// Both values, in the switch's order.
    pub const ALL: [Self; 2] = [Self::Light, Self::Dark];

    fn mode(self) -> Mode {
        match self {
            Self::Light => Mode::Light,
            Self::Dark => Mode::Dark,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }
}

/// Which way time runs on a page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Orientation {
    /// Time runs left to right.
    #[default]
    Horizontal,
    /// Time runs top to bottom.
    Vertical,
}

impl Orientation {
    /// Both values, in the switch's order.
    pub const ALL: [Self; 2] = [Self::Horizontal, Self::Vertical];

    fn label(self) -> &'static str {
        match self {
            Self::Horizontal => "Horizontal",
            Self::Vertical => "Vertical",
        }
    }
}

/// The UI zoom: a factor on the display's native pixels per point (egui's zoom factor), so 100 % is what the
/// display asks for at every native scale.
///
/// Kept between runs as its percentage; a saved value not in [Scale::ALL] reads back as the default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Scale {
    /// The display's native pixels per point.
    #[default]
    Z100,
    /// 1.25 times native.
    Z125,
    /// 1.5 times native.
    Z150,
    /// 2 times native.
    Z200,
}

impl Scale {
    /// Every value, in the switch's order.
    pub const ALL: [Self; 4] = [Self::Z100, Self::Z125, Self::Z150, Self::Z200];

    /// The zoom in percent of native.
    pub fn percent(self) -> u16 {
        match self {
            Self::Z100 => 100,
            Self::Z125 => 125,
            Self::Z150 => 150,
            Self::Z200 => 200,
        }
    }

    /// egui's zoom factor: pixels per point over the display's native pixels per point.
    pub fn zoom_factor(self) -> f32 {
        f32::from(self.percent()) / 100.0
    }

    /// The value of `percent`; none when the switch does not offer it.
    pub fn from_percent(percent: u16) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.percent() == percent)
    }

    fn label(self) -> String {
        format!("{} %", self.percent())
    }
}

impl Serialize for Scale {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_u16(self.percent())
    }
}

impl<'de> Deserialize<'de> for Scale {
    /// A percentage of [Scale::ALL]; anything else, a number off the set or an older form such as `Native`, is the
    /// default.
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Saved {
            Percent(u16),
            Other(serde::de::IgnoredAny),
        }
        Ok(match Saved::deserialize(d)? {
            Saved::Percent(p) => Self::from_percent(p).unwrap_or_default(),
            Saved::Other(_) => Self::default(),
        })
    }
}

/// The text size: a factor on the theme's text sizes ([eventfull_timeline::theme::Sizes]) and egui's own text styles,
/// apart from the zoom.
///
/// Kept between runs as its percentage; a saved value not in [TextSize::ALL] reads back as the default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextSize {
    /// The design's sizes.
    T100,
    /// 1.15 times the design's: about 1.5 pt more on its 10 to 13 pt texts.
    #[default]
    T115,
    /// 1.3 times.
    T130,
    /// 1.5 times.
    T150,
}

impl TextSize {
    /// Every value, in the switch's order.
    pub const ALL: [Self; 4] = [Self::T100, Self::T115, Self::T130, Self::T150];

    /// The size in percent of the design's.
    pub fn percent(self) -> u16 {
        match self {
            Self::T100 => 100,
            Self::T115 => 115,
            Self::T130 => 130,
            Self::T150 => 150,
        }
    }

    /// The factor on every text size.
    pub fn factor(self) -> f32 {
        f32::from(self.percent()) / 100.0
    }

    /// The value of `percent`; none when the switch does not offer it.
    pub fn from_percent(percent: u16) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.percent() == percent)
    }

    fn label(self) -> String {
        match self {
            Self::T100 => "1×",
            Self::T115 => "1.15×",
            Self::T130 => "1.3×",
            Self::T150 => "1.5×",
        }
        .to_owned()
    }
}

impl Serialize for TextSize {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_u16(self.percent())
    }
}

impl<'de> Deserialize<'de> for TextSize {
    /// A percentage of [TextSize::ALL]; anything else is the default.
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Saved {
            Percent(u16),
            Other(serde::de::IgnoredAny),
        }
        Ok(match Saved::deserialize(d)? {
            Saved::Percent(p) => Self::from_percent(p).unwrap_or_default(),
            Saved::Other(_) => Self::default(),
        })
    }
}

/// The gallery's switches and the chosen page: what the binary keeps between runs.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The chosen page's name; an unknown name shows the first page.
    pub page: String,
    /// Light or dark.
    pub theme: ThemeChoice,
    /// Which way time runs.
    pub orientation: Orientation,
    /// The wheel preset's id (IX-23); an unknown one is eventfull's.
    pub wheel: String,
    /// The UI zoom, relative to the display's native scale.
    pub scale: Scale,
    /// The text size, relative to the design's.
    pub text: TextSize,
    /// Repaint every frame, so the frame-time readout shows the full frame rate.
    pub continuous: bool,
    /// Record the gallery's own performance as tracks, shown under the Live page's stream; off by default.
    pub self_perf: bool,
    /// Mebibytes the self-performance run keeps in memory, 1 to [SELF_PERF_BOUND_MIB_MAX]: past them its oldest
    /// pieces are dropped. None: 32. A new run each time the switch goes on; nothing is written to disk.
    pub self_perf_bound_mib: Option<u32>,
    /// Trace the gallery's own work and show it live under any page (TL-382); off by default, and without effect in a
    /// build without the feature `trace`.
    pub trace: bool,
    /// Mebibytes the trace keeps in memory, 1 to [TRACE_BOUND_MIB_MAX]: past them its oldest pieces are dropped. None:
    /// 64. A new trace each time the switch goes on; nothing is written to disk.
    pub trace_bound_mib: Option<u32>,
}

/// The largest [Settings::self_perf_bound_mib].
pub const SELF_PERF_BOUND_MIB_MAX: u32 = 4096;
/// [Settings::self_perf_bound_mib] when none is set.
const SELF_PERF_BOUND_MIB_DEFAULT: u32 = 32;
/// The largest [Settings::trace_bound_mib].
pub const TRACE_BOUND_MIB_MAX: u32 = 4096;
/// [Settings::trace_bound_mib] when none is set.
const TRACE_BOUND_MIB_DEFAULT: u32 = 64;

/// A run's bound of the `mib` that the setting `name` says; refused out of 1 to `mib_max`.
fn bound_of(name: &str, mib: u32, mib_max: u32) -> Result<MemoryBound, String> {
    if !(1..=mib_max).contains(&mib) {
        return Err(format!("the setting {name} {mib} is out of 1 to {mib_max}"));
    }
    Ok(MemoryBound::dropping(u64::from(mib) << 20))
}

impl Settings {
    /// The self-performance run's bound in bytes; refused out of its range.
    pub fn self_perf_bound(&self) -> Result<MemoryBound, String> {
        let mib = self.self_perf_bound_mib.unwrap_or(SELF_PERF_BOUND_MIB_DEFAULT);
        bound_of("self_perf_bound_mib", mib, SELF_PERF_BOUND_MIB_MAX)
    }

    /// The trace's bound in bytes; refused out of its range.
    pub fn trace_bound(&self) -> Result<MemoryBound, String> {
        let mib = self.trace_bound_mib.unwrap_or(TRACE_BOUND_MIB_DEFAULT);
        bound_of("trace_bound_mib", mib, TRACE_BOUND_MIB_MAX)
    }

    /// The settings saved in `storage` under eframe's app key; the defaults when there are none or they do not read.
    pub fn restore(storage: Option<&dyn eframe::Storage>) -> Self {
        storage.and_then(|s| eframe::get_value(s, eframe::APP_KEY)).unwrap_or_default()
    }
}

/// The element whose pages write while shown, so frames count as continuous.
const LIVE_ELEMENT: &str = "Live";
/// The page list's width at first, in points.
const PAGE_LIST_PT: f32 = 220.0;
/// The margin around the chosen page, in points.
const PAGE_MARGIN_PX: f32 = 12.0;
/// The space before a group of the page list and between a page's parts, in points.
pub(crate) const GAP_PX: f32 = 6.0;
/// The space between a page's blocks, in points.
pub(crate) const GAP_WIDE_PX: f32 = 10.0;
/// The widest a story's lines run, in points, so they stay easy to read.
const STORY_W_MAX_PT: f32 = 900.0;
/// A story's title over the theme's caption size.
const STORY_TITLE_SCALE: f32 = 1.4;

/// The switches as a page sees them, and the host it reads the time from.
#[derive(Debug, Clone)]
pub struct Globals {
    /// The theme to paint with.
    pub theme: Theme,
    /// Which way time runs.
    pub orientation: Orientation,
    /// The host clock's tick at the frame's start.
    pub now: Tick,
    /// The host, for times within the frame.
    pub host: Arc<dyn Host>,
    /// What draws the lane bodies; none without wgpu, where a lane shows its texts alone.
    pub lanes: Option<Rc<RefCell<GpuLanes>>>,
    /// What draws video frames (TL-38); none without wgpu.
    pub pictures: Option<Rc<RefCell<GpuPictures>>>,
    /// Whether a page shows times it measured on the wall clock (a layout's milliseconds). Off, a page's picture
    /// depends on its data alone, as a snapshot needs.
    pub timings: bool,
}

impl Globals {
    /// Paints one lane over `rect`, time running `o`: its body on the GPU, then its texts with `painter`. Answers the
    /// labels the lane's edge cuts, for [eventfull_timeline::cut::show].
    pub fn paint_lane(&self, painter: &egui::Painter, rect: egui::Rect, o: eventfull_view::Orientation, body: Body<'_>) -> Vec<Cut> {
        self.paint_lane_in_focus(painter, (rect, o), body, None)
    }

    /// [Self::paint_lane] with what the pointer points at lit and the rest of the lane dimmed (TL-206).
    pub fn paint_lane_in_focus(
        &self,
        painter: &egui::Painter,
        (rect, o): (egui::Rect, eventfull_view::Orientation),
        body: Body<'_>,
        focus: Option<Focus>,
    ) -> Vec<Cut> {
        self.paint_layer(painter, (rect, o), body, (Layer::default(), focus))
    }

    /// [Self::paint_lane_in_focus] for a lane drawn as `layer`.
    pub fn paint_layer(
        &self,
        painter: &egui::Painter,
        (rect, o): (egui::Rect, eventfull_view::Orientation),
        body: Body<'_>,
        (layer, focus): (Layer, Option<Focus>),
    ) -> Vec<Cut> {
        let surface = Surface {
            track: eventfull_store::LaneTrack::of(TrackId(0)),
            rect,
            clip: rect.intersect(painter.clip_rect()),
            orientation: o,
            body,
            layer,
            focus: focus.map(Spotlight::full),
            highlight: None,
            filter: None,
            kept: &eventfull_timeline::kept::Kept::default(),
        };
        let mut none = NoBodies;
        match &self.lanes {
            Some(lanes) => paint_lane(painter, &mut *lanes.borrow_mut(), &self.theme, &surface),
            None => paint_lane(painter, &mut none, &self.theme, &surface),
        }
    }
}

/// Draws no lane bodies: the gallery without wgpu.
struct NoBodies;

impl SurfaceProvider for NoBodies {
    fn begin(&mut self) {}
    fn surface(&mut self, _theme: &Theme, _surface: &Surface<'_>) {}
    fn finish(&mut self) -> Option<egui::Shape> {
        None
    }
    fn moved(&mut self, _offset: egui::Vec2) -> Option<egui::Shape> {
        None
    }
}

/// One registered page and, once shown, its state.
struct Slot {
    entry: &'static PageEntry,
    page: Option<Box<dyn Page>>,
}

/// The gallery: switches on top, pages on the left, the chosen page in the middle.
pub struct Gallery {
    settings: Settings,
    slots: Vec<Slot>,
    /// The frame interval and CPU time readout.
    frames: FrameTimes,
    /// The self-performance recorder while [Settings::self_perf] is on.
    perf: SelfPerfState,
    /// The trace of the gallery's own work while [Settings::trace] is on.
    trace: TraceState,
    /// Where time, memory and the store's read times are read.
    host: Arc<dyn Host>,
    /// The wgpu render state the lane bodies draw through; none under glow.
    render_state: Option<RenderState>,
    /// The lane bodies' renderer, made on the first frame, or why there is none.
    lanes: Option<Result<Rc<RefCell<GpuLanes>>, NoWgpu>>,
    /// The video frames' renderer, made on the first frame, or why there is none.
    pictures: Option<Result<Rc<RefCell<GpuPictures>>, NoWgpu>>,
    /// The text size egui's text styles were last scaled to; none before the first frame.
    text_applied: Option<TextSize>,
    /// Whether pages show the times they measured; see [Globals::timings].
    timings: bool,
}

/// The self-performance run the gallery keeps in memory and the recorder it lends it to.
struct Recording {
    run: RunFile,
    perf: SelfPerf,
    bound: MemoryBound,
}

/// The self-performance recording while the switch is on, and why it stopped.
#[derive(Default)]
struct SelfPerfState {
    on: Option<Recording>,
    /// Why recording stopped, shown until the switch is turned on again.
    error: Option<String>,
}

impl SelfPerfState {
    /// Starts or stops recording to follow `wanted`: a new run in memory of `settings`' bound, read from `host`.
    fn follow(&mut self, wanted: bool, settings: &Settings, host: &Arc<dyn Host>) {
        match (wanted, self.on.is_some()) {
            (true, false) if self.error.is_none() => match start_self_perf(settings, host) {
                Ok(rec) => self.on = Some(rec),
                Err(e) => self.error = Some(e),
            },
            (false, true) => self.stop(),
            (false, false) => self.error = None,
            _ => {}
        }
    }

    /// Closes the recorder and finishes the run, which goes with it.
    fn stop(&mut self) {
        let Some(Recording { run, mut perf, .. }) = self.on.take() else {
            return;
        };
        let closed = perf.close().map_err(|e| e.to_string());
        drop(perf);
        let finished = run.close(CloseAs::Closed).map(drop).map_err(|e| e.to_string());
        if let Err(e) = closed.and(finished) {
            self.error.get_or_insert(e);
        }
    }

    /// The run as a page reads it.
    fn run(&self) -> Option<PerfRun> {
        let rec = self.on.as_ref()?;
        Some(PerfRun {
            run: rec.run.id(),
            chain: rec
                .run
                .memory_chain()
                .expect("a run never spilled reads no file")
                .expect("the gallery's run is in memory"),
            tracks: rec.perf.tracks()?,
            counts: rec.perf.counts(),
        })
    }

    /// Records one frame; a refusal stops recording.
    fn frame(&mut self, f: &eventfull_selfperf::Frame<'_>) {
        let Some(rec) = self.on.as_mut() else { return };
        if let Err(e) = rec.perf.frame(f) {
            self.error = Some(e.to_string());
            self.stop();
        }
    }

    /// "held 3.1 of 32 MiB, 0 MiB dropped" while on; "off" else.
    fn held(&self) -> String {
        let Some(rec) = self.on.as_ref() else { return "off".to_owned() };
        match rec.run.memory_held().expect("the gallery's run is in memory") {
            Ok(h) => held_text(&h, rec.bound),
            Err(e) => format!("held: {e}"),
        }
    }
}

/// The record of a run the gallery writes of itself: this build as its producer.
pub(crate) fn own_record() -> RunRecordOwned {
    let b = build_info!();
    let number = |n: &str| n.parse().expect("cargo's version numbers are numbers");
    let version = VersionOwned::new(
        number(env!("CARGO_PKG_VERSION_MAJOR")),
        number(env!("CARGO_PKG_VERSION_MINOR")),
        number(env!("CARGO_PKG_VERSION_PATCH")),
    );
    RunRecordOwned {
        producer: ProducerOwned {
            id: "eventfull-scenarios".into(),
            version: FullVersionOwned::new(b.name.into(), version),
            git_sha: b.git_sha.into(),
        },
        settings: None,
        inputs: vec![],
        covers: None,
        application: None,
        aliases: Vec::new(),
        covers_parts: Vec::new(),
    }
}

/// The project a run the gallery writes of itself lies in: in memory, of no person.
pub(crate) fn own_project() -> eventfull_store::ProjectOptions {
    eventfull_store::ProjectOptions::new(eventfull_core::Actor { id: eventfull_core::ActorId(0), session: 0 }, "gallery")
}

/// "held 3.1 of 32 MiB, 0.0 MiB dropped": what `held` says of a run of `bound` in memory.
pub(crate) fn held_text(held: &eventfull_store::MemoryHeld, bound: MemoryBound) -> String {
    let mib = |b: u64| b as f64 / f64::from(1 << 20);
    format!(
        "held {:.1} of {:.0} MiB, {:.1} MiB dropped",
        mib(held.bytes),
        mib(bound.bytes_max),
        mib(held.dropped_bytes)
    )
}

/// A recorder at the default settings, attached to a new run in memory bounded as `settings` say.
fn start_self_perf(settings: &Settings, host: &Arc<dyn Host>) -> Result<Recording, String> {
    let bound = settings.self_perf_bound()?;
    let options = RunOptions { lineage: None, ..RunOptions::live() };
    let mut run = RunFile::memory(own_project(), bound, &own_record(), options).map_err(|e| e.to_string())?;
    let perf = SelfPerf::attach(&mut run, &eventfull_selfperf::Settings::default(), Arc::clone(host)).map_err(|e| e.to_string())?;
    Ok(Recording { run, perf, bound })
}

impl Gallery {
    /// A gallery showing `settings` on the system's clock, its lane bodies drawn through `render_state` (eframe's
    /// wgpu renderer; none under glow, where lanes show their texts alone and the gallery says why).
    pub fn new(settings: Settings, render_state: Option<RenderState>) -> Self {
        Self::with_host(settings, Arc::new(SystemHost::new()), render_state)
    }

    /// A gallery showing `settings`, reading the time from `host`, its lane bodies drawn through `render_state`.
    pub fn with_host(settings: Settings, host: Arc<dyn Host>, render_state: Option<RenderState>) -> Self {
        let slots = entries().into_iter().map(|entry| Slot { entry, page: None }).collect();
        Self {
            settings,
            slots,
            frames: FrameTimes::default(),
            perf: SelfPerfState::default(),
            trace: TraceState::default(),
            host,
            render_state,
            lanes: None,
            pictures: None,
            text_applied: None,
            timings: true,
        }
    }

    /// This gallery with its pages showing no measured times, so that a page's picture is the same on every run.
    #[must_use]
    pub fn without_timings(mut self) -> Self {
        self.timings = false;
        self
    }

    /// Replaces the page named `name` with `page`, made by the caller: a test puts a page that opens its own file and
    /// device in a slot. Whether a page of that name is registered.
    pub fn set_page(&mut self, name: &str, page: Box<dyn Page>) -> bool {
        match self.slots.iter_mut().find(|s| s.entry.name == name) {
            Some(slot) => {
                slot.page = Some(page);
                true
            }
            None => false,
        }
    }

    /// The switches and the chosen page.
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// The switches and the chosen page, to change them.
    pub fn settings_mut(&mut self) -> &mut Settings {
        &mut self.settings
    }

    /// The name of the page shown; none when no page is registered.
    pub fn shown(&self) -> Option<&'static str> {
        self.chosen().and_then(|i| self.slots.get(i)).map(|s| s.entry.name)
    }

    /// Whether the page shown has all its background work done, after waiting up to `timeout` for the work in flight;
    /// true before the page is made.
    pub fn settle(&self, timeout: std::time::Duration) -> bool {
        let slot = self.chosen().and_then(|i| self.slots.get(i));
        slot.and_then(|s| s.page.as_ref()).is_none_or(|p| p.settle(timeout))
    }

    /// The element of the page shown.
    fn shown_element(&self) -> Option<&'static str> {
        self.chosen().and_then(|i| self.slots.get(i)).map(|s| s.entry.element)
    }

    fn chosen(&self) -> Option<usize> {
        let named = self.slots.iter().position(|s| s.entry.name == self.settings.page);
        named.or(if self.slots.is_empty() { None } else { Some(0) })
    }

    /// Draws the gallery into the whole of `ui`. `cpu` is the host's time spent on the previous frame, if it
    /// measures one (eframe's `cpu_usage`).
    pub fn ui(&mut self, ui: &mut Ui, cpu: Option<FrameSecs>) {
        // before the first mark of the frame, so that a trace just started has the whole of it
        self.trace.follow(&self.settings, ui.ctx());
        let _marked = logweaver_marks::span!("gallery.frame");
        // inside the frame: right before it on its lane they would be drawn as one with it, and hide its name
        eventfull_timeline::marks::input(ui.ctx());
        eventfull_timeline::marks::repaint_causes(ui.ctx());
        let start = self.host.now();
        self.perf.follow(self.settings.self_perf, &self.settings, &self.host);
        let report = self.pages(ui, cpu, start);
        let f = eventfull_selfperf::Frame {
            start,
            end: self.host.now(),
            continuous: self.settings.continuous || self.shown_element() == Some(LIVE_ELEMENT),
            layout: report.layout,
            caches_bytes: report.caches_bytes,
            group_sums_bytes: report.group_sums_bytes,
            ingested_items: report.ingested_items,
            slowest_lane: report.slowest_lane.map(|(name, time)| LaneCost { name, time }),
        };
        self.perf.frame(&f);
    }

    /// Whether the gallery records its own performance now.
    pub fn records_self_perf(&self) -> bool {
        self.perf.on.is_some()
    }

    /// The self-performance run as a page reads it while it records.
    pub fn self_perf_run(&self) -> Option<PerfRun> {
        self.perf.run()
    }

    /// What the switch shows of the run: what it holds of its bound and what the bound dropped.
    pub fn self_perf_held(&self) -> String {
        self.perf.held()
    }

    /// Why recording stopped, until the switch goes on again.
    pub fn self_perf_error(&self) -> Option<&str> {
        self.perf.error.as_deref()
    }

    /// Seals the self-performance run's open chunks now, where a page reading it sees them at its next frame.
    pub fn flush_self_perf(&mut self) {
        if let Some(rec) = self.perf.on.as_mut()
            && let Err(e) = rec.perf.flush()
        {
            self.perf.error = Some(e.to_string());
            self.perf.stop();
        }
    }

    /// The panel of the gallery's trace while [Settings::trace] is on.
    pub fn trace_panel(&self) -> Option<&eventfull_timeline::trace_panel::TracePanel> {
        self.trace.panel()
    }

    /// Why the trace stopped or did not start, until the switch goes on again.
    pub fn trace_error(&self) -> Option<&str> {
        self.trace.error()
    }

    /// Closes the self-performance recorder and the trace and finishes their runs, where they are recorded.
    pub fn close(&mut self) {
        self.trace.stop();
        self.perf.stop();
    }

    /// The switches, the page list and the chosen page; what the chosen page reported.
    fn pages(&mut self, ui: &mut Ui, cpu: Option<FrameSecs>, now: Tick) -> FrameReport {
        let ctx = ui.ctx().clone();
        self.apply_scale(&ctx);
        self.apply_text_size(&ctx);
        theme::compact(ui);
        let egui_theme = match self.settings.theme {
            ThemeChoice::Light => egui::Theme::Light,
            ThemeChoice::Dark => egui::Theme::Dark,
        };
        if ctx.theme() != egui_theme {
            ctx.set_theme(egui_theme);
        }
        let (time, dt) = ctx.input(|i| (i.time, i.unstable_dt));
        self.frames.push(FloatSecs::of(time), FrameSecs::of(dt), cpu);
        if self.settings.continuous {
            ctx.request_repaint();
        }
        let wheel = WheelPreset::from_id(&self.settings.wheel).unwrap_or_default();
        set_input_map(&ctx, InputMap::preset(wheel));
        let fonts_bound = theme::install_fonts(&ctx);
        theme::install_tooltip_delay(&ctx);
        let render_state = self.render_state.as_ref();
        let lanes = self
            .lanes
            .get_or_insert_with(|| GpuLanes::new(&ctx, render_state).map(|l| Rc::new(RefCell::new(l))));
        let pictures = self
            .pictures
            .get_or_insert_with(|| GpuPictures::new(&ctx, render_state).map(|p| Rc::new(RefCell::new(p))));
        let g = Globals {
            theme: Theme::of(self.settings.theme.mode()).text_scaled(self.settings.text.factor()),
            orientation: self.settings.orientation,
            now,
            host: Arc::clone(&self.host),
            lanes: lanes.as_ref().ok().map(Rc::clone),
            pictures: pictures.as_ref().ok().map(Rc::clone),
            timings: self.timings,
        };

        Panel::top("gallery-switches").show(ui, |ui| self.switches(ui));
        Panel::left("gallery-pages").resizable(true).default_size(PAGE_LIST_PT).show(ui, |ui| self.list(ui));
        if fonts_bound && self.trace.panel().is_some() {
            Panel::bottom("gallery-trace")
                .resizable(true)
                .default_size(trace::PANEL_PT)
                .show(ui, |ui| self.trace.ui(ui, &g));
        }
        let chosen = self.chosen();
        let run = self.perf.run();
        let mut report = FrameReport::default();
        // spirit-level: allow(egui-panel-api) egui 0.38: `show` takes the Ui, `show_inside` is its deprecated name
        CentralPanel::default()
            .frame(Frame::new().fill(g.theme.colors.bg).inner_margin(PAGE_MARGIN_PX))
            .show(ui, |ui| {
                // text in the theme's fonts panics in egui until they are bound, from the second frame on
                if !fonts_bound {
                    return;
                }
                let Some(slot) = chosen.and_then(|i| self.slots.get_mut(i)) else {
                    ui.label("No page is registered.");
                    return;
                };
                story_ui(ui, &g.theme, slot.entry);
                let page = slot.page.get_or_insert_with(slot.entry.make);
                page.self_perf(run.as_ref());
                let _marked = logweaver_marks::span!("gallery.page", page: str plain = slot.entry.name);
                page.ui(ui, &g);
                report = page.report();
            });
        report
    }

    /// Keeps egui's zoom factor on the switch. It is relative to the native pixels per point, so a native scale
    /// that changes (a Wayland display reports its own after the first frames) needs nothing redone. A zoom that
    /// differs (the first frame, a zoom egui restored from its own memory, a click) applies from the next pass, so
    /// this pass is discarded: the frame painted already has the chosen zoom. Keyboard zoom is off, the switch is the
    /// only zoom.
    fn apply_scale(&self, ctx: &Context) {
        let zoom = self.settings.scale.zoom_factor();
        if ctx.options(|o| o.zoom_with_keyboard) {
            ctx.options_mut(|o| o.zoom_with_keyboard = false);
        }
        if ctx.zoom_factor() != zoom {
            ctx.set_zoom_factor(zoom);
            ctx.request_discard("the gallery's zoom changed");
        }
    }

    /// Keeps egui's text styles at the switch's size over egui's defaults; the theme's sizes take it in [Globals].
    fn apply_text_size(&mut self, ctx: &Context) {
        let text = self.settings.text;
        if self.text_applied == Some(text) {
            return;
        }
        let defaults = egui::Style::default().text_styles;
        ctx.all_styles_mut(|style| {
            for (name, font) in &defaults {
                let size = font.size * text.factor();
                style.text_styles.insert(name.clone(), egui::FontId::new(size, font.family.clone()));
            }
        });
        self.text_applied = Some(text);
    }

    fn switches(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            build_info_label(ui, &build_info!());
            ui.separator();
            let s = &mut self.settings;
            for t in ThemeChoice::ALL {
                ui.selectable_value(&mut s.theme, t, t.label());
            }
            ui.separator();
            for o in Orientation::ALL {
                ui.selectable_value(&mut s.orientation, o, o.label());
            }
            ui.separator();
            wheel_switch(ui, &mut s.wheel);
            ui.separator();
            ui.label("Zoom");
            let native = ui.ctx().native_pixels_per_point().unwrap_or(1.0);
            for sc in Scale::ALL {
                let ppp = native * sc.zoom_factor();
                ui.selectable_value(&mut s.scale, sc, sc.label())
                    .on_hover_text(format!("{} of the display's native scale: {ppp:.2} pixels per point", sc.label()));
            }
            let ppp = ui.ctx().pixels_per_point();
            ui.label(RichText::new(format!("{ppp:.2} px/pt")).monospace())
                .on_hover_text(format!("Pixels per point now; the display's native scale is {native:.2}"));
            ui.separator();
            ui.label("Text");
            for t in TextSize::ALL {
                ui.selectable_value(&mut s.text, t, t.label())
                    .on_hover_text(format!("Every text at {} % of the design's size, apart from the zoom", t.percent()));
            }
            ui.separator();
            ui.checkbox(&mut s.continuous, "Repaint continuously")
                .on_hover_text("Repaint every frame, so the frame times show the full frame rate");
            ui.checkbox(&mut s.self_perf, "Self-performance").on_hover_text(
                "Record the gallery's frame times, store time, memory and ingest rate as tracks, in memory, a new run each time it goes on; the Live page shows them under its stream",
            );
            trace::switch(ui, &mut s.trace);
            if let Some(Err(e)) = &self.lanes {
                ui.separator();
                ui.colored_label(ui.visuals().error_fg_color, e.to_string());
            }
            // off, the switch alone says so: the room keeps the switches on two lines
            if self.perf.on.is_some() {
                ui.label(RichText::new(self.perf.held()).monospace())
                    .on_hover_text("What the self-performance run holds of its bound (the setting self_perf_bound_mib), and what the bound dropped");
            }
            if let Some(e) = &self.perf.error {
                ui.label(RichText::new(format!("self-performance stopped: {e}")).monospace());
            }
            if let Some(e) = self.trace.error() {
                ui.label(RichText::new(format!("trace stopped: {e}")).monospace());
            }
            ui.separator();
            frames::readout(ui, &self.frames);
        });
    }

    /// The page list: groups, then elements, an element with several pages folding them under its name.
    fn list(&mut self, ui: &mut Ui) {
        let chosen = self.chosen();
        let chosen_element = chosen.and_then(|i| self.slots.get(i)).map(|s| (s.entry.group, s.entry.element));
        let entries: Vec<&'static PageEntry> = self.slots.iter().map(|s| s.entry).collect();
        let mut picked = None;
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let mut i = 0;
            while let Some(first) = entries.get(i) {
                let key = (first.group, first.element);
                if i == 0 || entries.get(i - 1).is_some_and(|e| e.group != first.group) {
                    ui.add_space(GAP_PX);
                    ui.label(RichText::new(first.group).strong());
                }
                let n = entries.iter().skip(i).take_while(|e| (e.group, e.element) == key).count();
                let mut item = |ui: &mut Ui, k: usize| {
                    if let Some(e) = entries.get(k)
                        && ui.selectable_label(chosen == Some(k), e.name).clicked()
                    {
                        picked = Some(e.name);
                    }
                };
                if n == 1 {
                    item(ui, i);
                } else {
                    egui::CollapsingHeader::new(first.element)
                        .id_salt(("gallery-element", first.group, first.element))
                        .default_open(chosen_element == Some(key))
                        .show(ui, |ui| (i..i + n).for_each(|k| item(ui, k)));
                }
                i += n;
            }
        });
        if let Some(name) = picked {
            name.clone_into(&mut self.settings.page);
        }
    }
}

/// The wheel presets in a menu, which keeps the switches on their lines.
fn wheel_switch(ui: &mut Ui, id: &mut String) {
    let chosen = WheelPreset::from_id(id).unwrap_or_default();
    let shown = ui.menu_button(format!("Wheel: {}", chosen.title()), |ui| {
        for p in WheelPreset::ALL {
            if ui.selectable_label(chosen == p, p.title()).on_hover_text(wheel_hover(p)).clicked() {
                p.id().clone_into(id);
                ui.close();
            }
        }
    });
    shown.response.on_hover_text(wheel_hover(chosen));
}

/// What `preset`'s keys do over a timeline, for its switch's hover.
fn wheel_hover(preset: WheelPreset) -> &'static str {
    match preset {
        WheelPreset::Eventfull => "Over a timeline: Ctrl and the wheel zoom, Shift scrolls time, Alt scrolls five times as far",
        WheelPreset::Resolve => "Over a timeline: Alt and the wheel zoom, Ctrl scrolls time, Shift scrolls five times as far",
    }
}

/// The chosen page's title and story above it, its lines kept to a readable width.
fn story_ui(ui: &mut Ui, theme: &Theme, entry: &PageEntry) {
    let c = &theme.colors;
    let title = egui::FontId::new(theme.sizes.text_caption_px * STORY_TITLE_SCALE, theme.caption_font().family);
    ui.scope(|ui| {
        ui.set_max_width(ui.available_width().min(STORY_W_MAX_PT));
        ui.label(RichText::new(entry.name).font(title).color(c.ink));
        ui.label(RichText::new(entry.element).font(theme.ui_font()).color(c.ink3));
        ui.add_space(GAP_PX);
        for (lead, text) in entry.story.paragraphs() {
            let mut job = egui::text::LayoutJob::default();
            let format = |font, color| egui::TextFormat { font_id: font, color, ..Default::default() };
            job.append(lead, 0.0, format(theme.caption_font(), c.ink));
            job.append(text, theme.sizes.text_ui_px * 0.5, format(theme.ui_font(), c.ink2));
            ui.add(egui::Label::new(job).wrap());
            ui.add_space(GAP_PX * 0.5);
        }
    });
    ui.separator();
}
