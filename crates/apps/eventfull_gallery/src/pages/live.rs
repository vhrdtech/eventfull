//! The live page: a stream written while it is shown, on the host clock, its newest seconds in an event lane. With
//! the Self-performance switch on, the gallery's own tracks follow as lanes under it on the same axis (frame times,
//! store time, memory, ingest rate, hitches), so a hitch lines up with what the stream did; Burst writes
//! [BURST_ITEMS] items in one frame to make one. The lanes follow now until a drag pans them away. Every time is the
//! gallery's host's ([Globals::host]), so a test sets it.

use egui::{Align2, Rect, RichText, Sense, Ui, UiBuilder, vec2};
use eventfull_core::TrackId;
use eventfull_samples::{Item, LiveEvents};
use eventfull_selfperf::{HITCH_CPU, HITCH_LATE, Tracks, host, tracks};
use eventfull_store::{ChainReader, MemoryChain};
use eventfull_time::Clock;
use eventfull_time::{AxisAnchor, FloatSecs, Tick};
use eventfull_timeline::theme::Theme;
use eventfull_timeline::{events, series};
use eventfull_view::events::{CountScale, EventLaneInput, FlagMasks, FlagTable, GroupGlyph};
use eventfull_view::ruler::RulerStyle;
use eventfull_view::series::{Channels, SeriesLaneInput, SeriesTrack};
use eventfull_view::{TimeAxis, ViewState, Viewport, Window};
use exact_units::Nanos;

use super::panel::{Band, Bands, HEAD_H_PT, HEAD_V_PT, cells, pan_and_zoom, ruler_band};
use super::ruler::view_orientation;
use crate::{FrameReport, Globals, Orientation, Page, PageEntry, PerfRun, Story};
use eventfull_timeline::surface::Body;

inventory::submit! {
    PageEntry {
        name: "Live stream",
        group: "Live",
        element: "Live",
        order: 1100,
        story: Story {
            problem: "During a test run, data arrives at 2 000 items a second while you watch. The view should follow \
                      the newest data without stutter, and a hitch in the UI should be traceable to what caused it.",
            setup: "A stream written while the page is shown, on the host clock, its newest seconds in an event lane \
                    that follows now. With Self-performance on top, the gallery's own frame times, store time, memory \
                    and ingest rate follow as lanes under it on the same axis.",
            try_it: "Turn on Self-performance, then press Burst to write many items in one frame: a hitch shows in the \
                     frame-time lane at the same instant as the burst. Drag to pan away from now; the lanes stop \
                     following.",
            solution: "The store lets a reader follow a chain still being written, and the lane reads only its window. \
                       The gallery records its own performance as tracks of a run in memory, so they draw like any data.",
        },
        make: || Box::new(LivePage::new()),
    }
}

/// Items a second the stream writes.
const RATE_HZ: i64 = 2000;
/// Most items a frame writes at its rate: after a longer pause the stream goes on from now.
const PER_FRAME_MAX: i64 = 20_000;
/// Items Burst writes in one frame.
const BURST_ITEMS: i64 = 200_000;
/// Every this many items one has the error flag.
const ERROR_EVERY: u64 = 97;
/// The span shown while following, in seconds.
const SPAN: FloatSecs = FloatSecs::of(10.0);
/// Lanes' thickness across: the stream's event lane and each performance lane, horizontal and vertical.
const STREAM_LANE_PT: [f32; 2] = [40.0, 110.0];
const PERF_LANE_PT: [f32; 2] = [52.0, 110.0];
const NS_PER_S: i64 = 1_000_000_000;

fn across(pt: [f32; 2], o: Orientation) -> f32 {
    match o {
        Orientation::Horizontal => pt[0],
        Orientation::Vertical => pt[1],
    }
}

/// The stream's flag bits.
fn stream_flags() -> &'static FlagTable {
    static T: std::sync::OnceLock<FlagTable> = std::sync::OnceLock::new();
    T.get_or_init(|| FlagTable::named(&[(0, "error")], FlagMasks { error: 1, warning: 0 }).expect("bit 0"))
}

/// The hitch track's flag bits.
fn hitch_flags() -> &'static FlagTable {
    static T: std::sync::OnceLock<FlagTable> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        FlagTable::named(&[(0, "long pass"), (1, "late")], FlagMasks { error: HITCH_CPU, warning: HITCH_LATE }).expect("bits 0 and 1")
    })
}

/// One performance lane: its track's label, its unit, and what it is drawn from.
struct PerfLane {
    label: &'static str,
    track: TrackId,
    /// A series' opened track; none for the hitch events.
    series: Option<(SeriesTrack, &'static str)>,
}

/// The run of a chain read by itself: nothing on this page names an item by it.
const NO_RUN: eventfull_core::RunId = eventfull_core::RunId { record: [0; 16], nonce: 0 };

/// The self-performance run as read so far: opened once, then followed in place at each flush.
struct PerfLanes {
    chain: ChainReader<MemoryChain>,
    lanes: Vec<PerfLane>,
}

impl PerfLanes {
    /// The chain of `run`, a lane for each of the recorder's tracks.
    fn open(run: &PerfRun) -> Result<Self, String> {
        let chain = run.reader().map_err(|e| e.to_string())?;
        let lanes = Self::lanes(&chain, &run.tracks)?;
        Ok(Self { chain, lanes })
    }

    /// The lanes of `tracks` in `chain`, the hitch track's before its first hitch too.
    fn lanes(chain: &ChainReader<MemoryChain>, tracks: &Tracks) -> Result<Vec<PerfLane>, String> {
        let mut lanes = Vec::new();
        for ((label, unit), track) in tracks::SERIES.into_iter().zip(["s", "s", "B", "/s"]).zip(tracks.series()) {
            let t = SeriesTrack::open(chain, track).map_err(|e| e.to_string())?;
            lanes.push(PerfLane { label, track, series: Some((t, unit)) });
        }
        lanes.push(PerfLane { label: tracks::HITCH, track: tracks.hitch, series: None });
        Ok(lanes)
    }

    /// Reads what the run added since the last read, never the whole run again unless the store must; the series
    /// lanes of tracks that changed take their new extent.
    fn refresh(&mut self, tracks: &Tracks) -> Result<(), String> {
        let r = self.chain.refresh().map_err(|e| e.to_string())?;
        if r.described || r.reopened {
            self.lanes = Self::lanes(&self.chain, tracks)?;
            return Ok(());
        }
        for lane in &mut self.lanes {
            if let Some((t, _)) = lane.series.as_mut()
                && r.tracks.contains(&lane.track)
            {
                t.refresh(&self.chain).map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }
}

struct LivePage {
    live: Result<LiveEvents, String>,
    view: Result<ViewState, String>,
    /// The ruler's style; the ruler's head switches it.
    ruler_style: RulerStyle,
    /// The window follows now; a pan stops it.
    follow: bool,
    /// The host tick the stream wrote up to.
    written_to: Option<i64>,
    written: u64,
    burst: bool,
    report: FrameReport,
    /// None while the switch is off; else the run as last read, and what reading it gave.
    perf: Option<(PerfRun, Result<PerfLanes, String>)>,
    error: Option<String>,
}

impl LivePage {
    fn new() -> Self {
        let clock = host::clock().map_err(|e| e.to_string());
        let live = clock.clone().and_then(|c| LiveEvents::new(c, "live.stream").map_err(|e| e.to_string()));
        // the window is placed at the first frame, while following
        let view = clock.and_then(|c| {
            Window::new(AxisAnchor::new(c.key(), Tick(0)), FloatSecs::of(-SPAN.get()), SPAN)
                .and_then(|w| ViewState::new(c, w))
                .map_err(|e| e.to_string())
        });
        Self {
            live,
            view,
            ruler_style: RulerStyle::Compact,
            follow: true,
            written_to: None,
            written: 0,
            burst: false,
            report: FrameReport::default(),
            perf: None,
            error: None,
        }
    }

    /// Writes the stream's items from where it stopped up to `now`, an item each 1 / [RATE_HZ] s, and a burst at the
    /// last of them when asked; how many it wrote. The first frame writes none: the stream starts there.
    fn write(&mut self, now: i64) -> Result<u64, String> {
        let Ok(live) = self.live.as_mut() else { return Ok(0) };
        let Some(written_to) = self.written_to else {
            self.written_to = Some(now);
            return Ok(0);
        };
        let step = NS_PER_S / RATE_HZ;
        // after a long pause the stream goes on from PER_FRAME_MAX items before now
        let from = written_to.max(now - PER_FRAME_MAX * step);
        // whole items only: the rest of the time goes to the next frame
        let steady = (now - from) / step;
        let to = from + steady * step;
        let burst = if std::mem::take(&mut self.burst) { BURST_ITEMS } else { 0 };
        for k in 0..steady + burst {
            let t = if k < steady { from + (k + 1) * step } else { to };
            let flags = u32::from(self.written.is_multiple_of(ERROR_EVERY));
            let item = Item {
                start: Tick(t),
                end: Tick(t),
                flags,
                payload: self.written.to_le_bytes().to_vec(),
            };
            live.push(&item).map_err(|e| e.to_string())?;
            self.written += 1;
        }
        self.written_to = Some(to);
        Ok(u64::try_from(steady + burst).expect("no fewer than none"))
    }

    fn controls(&mut self, ui: &mut Ui, g: &Globals) {
        let t = &g.theme;
        ui.label(
            RichText::new("A stream written now · drag: pan (stops following) · Ctrl+wheel: zoom · the Self-performance switch adds the gallery's own tracks")
                .font(t.ui_font())
                .color(t.colors.ink2),
        );
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut self.follow, "Follow now").on_hover_text("Keep the newest seconds in view");
            if ui.button("Burst").on_hover_text(format!("Write {BURST_ITEMS} items in one frame")).clicked() {
                self.burst = true;
            }
        });
        ui.label(RichText::new(self.status()).font(t.ui_font()).color(t.colors.ink3));
    }

    /// "live · 1234567 items written · self-performance 5 tracks, 12 flushes", with what the recorder left out and
    /// what stopped it.
    fn status(&self) -> String {
        let perf = match &self.perf {
            None => "self-performance off".to_owned(),
            Some((run, Ok(p))) => format!(
                "self-performance {} tracks, {} flushes, {} points cut, {} frames out of order",
                p.lanes.len(),
                run.counts.flushes,
                run.counts.cut_points,
                run.counts.refused_frames
            ),
            Some((_, Err(e))) => format!("self-performance not read yet: {e}"),
        };
        let slowest = self
            .report
            .slowest_lane
            .map_or_else(String::new, |(n, t)| format!(" · slowest lane {n} {:.2} ms", t.get() as f64 / 1e6));
        let err = self.error.as_ref().map_or_else(String::new, |e| format!(" · {e}"));
        format!("live · {} items written · {perf}{slowest}{err}", self.written)
    }

    /// The ruler, the stream's lane and the performance lanes, stacked from the top left of `ui`.
    fn lanes(&mut self, ui: &mut Ui, g: &Globals, now: i64) -> Result<(), String> {
        let o = g.orientation;
        let (event_px, perf_px) = (across(STREAM_LANE_PT, o), across(PERF_LANE_PT, o));
        let head = match o {
            Orientation::Horizontal => HEAD_H_PT,
            Orientation::Vertical => HEAD_V_PT,
        };
        let bands = Bands::new(ui.available_size(), &g.theme, o, (event_px, head), self.ruler_style);
        let n_perf = self.perf.as_ref().and_then(|(_, p)| p.as_ref().ok()).map_or(0, |p| p.lanes.len());
        #[expect(clippy::cast_precision_loss, reason = "a few lanes")]
        let total = bands.thick + event_px + perf_px * n_perf as f32;
        let origin = ui.cursor().min;
        let size = match o {
            Orientation::Horizontal => vec2(ui.available_width(), total),
            Orientation::Vertical => vec2(total, ui.available_height()),
        };
        ui.allocate_rect(Rect::from_min_size(origin, size), Sense::hover());
        let Ok(view) = self.view.as_mut() else { return Ok(()) };
        if self.follow {
            let span = view.window().span().get();
            let w = Window::new(AxisAnchor::new(view.clock().key(), Tick(now)), FloatSecs::of(-span), FloatSecs::of(span))
                .map_err(|e| e.to_string())?;
            view.set_window(w).map_err(|e| e.to_string())?;
        }
        let before = view.window();
        let Some(band) = ruler_band(ui, g, origin, &bands, view, ("live.stream", &mut self.ruler_style)).map_err(|e| e.to_string())? else {
            return Ok(());
        };
        let Some(vp) = Viewport::new(f64::from(bands.body_len)) else {
            return Ok(());
        };
        // the performance lanes pan and zoom the same view
        let perf_from = bands.thick + event_px;
        let (_, perf_body) = cells(o, origin, (perf_from, (perf_px * n_perf as f32).max(1.0)), bands.head, bands.body_len);
        let child = ui.new_child(UiBuilder::new().id_salt("live-perf-lanes").max_rect(perf_body));
        pan_and_zoom(&child, perf_body, o, vp, view).map_err(|e| e.to_string())?;
        let after = view.window();
        if after.start().get() != before.start().get() && after.span().get() == before.span().get() {
            self.follow = false;
        }
        let (vo, theme, painter) = (view_orientation(o), &g.theme, ui.painter());
        let host = &*g.host;
        let mut timing = LaneTiming::default();
        if let Ok(live) = &self.live {
            let started = host.now();
            let reads = live.reads().map_err(|e| e.to_string())?;
            let lane =
                event_lane(painter, theme, (&band.axis, &band.clock), band.body, vo, stream_flags(), &reads).map_err(|e| e.to_string())?;
            let laid = host.now();
            g.paint_lane(painter, band.body, vo, Body::Events(&lane));
            timing.add("live.stream", (started, laid, host.now()));
        }
        let mut held = self.live.as_ref().map(LiveEvents::held_bytes).unwrap_or_default();
        if let Some((_, Ok(perf))) = &self.perf {
            held.group_sums += perf.chain.group_sums().bytes;
            for (k, lane) in perf.lanes.iter().enumerate() {
                #[expect(clippy::cast_precision_loss, reason = "a few lanes")]
                let (head, body) = cells(o, origin, (perf_from + perf_px * k as f32, perf_px), bands.head, bands.body_len);
                let times = perf_lane(painter, g, (&band, view.cursor()), (head, body, vo, perf_px), perf, lane)?;
                timing.add(lane.label, times);
            }
        }
        self.report.caches_bytes = held.cache as u64;
        self.report.group_sums_bytes = held.group_sums as u64;
        self.report.layout = timing.layout;
        self.report.slowest_lane = timing.slowest;
        Ok(())
    }
}

/// Lanes' times in a frame: their layout summed, and the slowest lane with its layout and paint.
#[derive(Default)]
struct LaneTiming {
    layout: Nanos<u64>,
    slowest: Option<(&'static str, Nanos<u64>)>,
}

impl LaneTiming {
    /// Adds lane `name` started, laid out and painted at the three ticks.
    fn add(&mut self, name: &'static str, (started, laid, painted): (Tick, Tick, Tick)) {
        let took = |a: Tick, b: Tick| Nanos::new(u64::try_from(b.0 - a.0).unwrap_or(0));
        self.layout += took(started, laid);
        let total = took(started, painted);
        if self.slowest.is_none_or(|(_, s)| total > s) {
            self.slowest = Some((name, total));
        }
    }
}

/// Paints performance lane `lane` of `perf` into `head` and `body` on `band`'s axis, `across_px` thick; when it
/// started, was laid out and painted on `host`'s clock.
fn perf_lane(
    painter: &egui::Painter,
    g: &Globals,
    (band, cursor): (&Band, Option<Tick>),
    (head, body, vo, across_px): (Rect, Rect, eventfull_view::Orientation, f32),
    perf: &PerfLanes,
    lane: &PerfLane,
) -> Result<(Tick, Tick, Tick), String> {
    let (theme, host) = (&g.theme, &*g.host);
    let started = host.now();
    painter.rect_filled(head, 0.0, theme.colors.surface);
    painter.text(head.left_top() + vec2(8.0, 6.0), Align2::LEFT_TOP, lane.label, theme.label_font(), theme.colors.ink);
    let laid = if let Some((track, unit)) = &lane.series {
        let input = SeriesLaneInput {
            budget: Default::default(),
            digits: eventfull_view::series::Digits::DEFAULT,
            digits_from: eventfull_view::series::DigitsFrom::Span,
            width: eventfull_view::series::NumberWidth::Natural,
            readout: eventfull_view::series::CursorReadout::Held,
            end: None,
            axis: &band.axis,
            clock: &band.clock,
            map: None,
            orientation: vo,
            across_px: f64::from(across_px),
            channels: Channels::Overlay,
            unit: (*unit).into(),
            names: &[],
            value: &Default::default(),
            cursor,
            hover: None,
            wrap: None,
        };
        let r = eventfull_view::series::layout(&perf.chain, track, &input).map_err(|e| e.to_string())?;
        let laid = host.now();
        series::paint_value_axis(painter, head, vo, theme, &r);
        g.paint_lane(painter, body, vo, Body::Series(&r));
        laid
    } else {
        let own = perf.chain.event_reads(lane.track).map_err(|e| e.to_string())?;
        let reads = eventfull_store::JoinedReads::new(NO_RUN, own, None);
        let r = event_lane(painter, theme, (&band.axis, &band.clock), body, vo, hitch_flags(), &reads).map_err(|e| e.to_string())?;
        let laid = host.now();
        g.paint_lane(painter, body, vo, Body::Events(&r));
        laid
    };
    Ok((started, laid, host.now()))
}

/// An event lane of `reads` laid out for `body` on `axis`, flags named by `flags`.
fn event_lane(
    painter: &egui::Painter,
    theme: &Theme,
    (axis, clock): (&TimeAxis, &Clock),
    body: Rect,
    vo: eventfull_view::Orientation,
    flags: &FlagTable,
    reads: &eventfull_store::JoinedReads<'_>,
) -> Result<eventfull_view::events::EventLane, eventfull_view::events::EventLaneError> {
    let width = events::label_width(painter, theme);
    let across_px = f64::from(match vo {
        eventfull_view::Orientation::Horizontal => body.height(),
        eventfull_view::Orientation::Vertical => body.width(),
    });
    let look = |_: u64, _: u32, _: &mut eventfull_view::Texts| {};
    let input = EventLaneInput {
        axis,
        clock,
        map: None,
        orientation: vo,
        across_px,
        flags,
        glyph: GroupGlyph::default(),
        scale: CountScale::default(),
        labels: false,
        shown_at: None,
        explain: false,
        width: &width,
        line_px: events::line_px(theme),
        look: &look,
        rows: None,
    };
    eventfull_view::events::layout(reads, &input)
}

impl Page for LivePage {
    fn ui(&mut self, ui: &mut Ui, g: &Globals) {
        let now = g.now.0;
        match self.write(now) {
            Ok(n) => self.report.ingested_items = n,
            Err(e) => self.error = Some(e),
        }
        self.controls(ui, g);
        if let Err(e) = &self.live {
            ui.label(format!("No live stream: {e}"));
            return;
        }
        if let Err(e) = self.lanes(ui, g, now) {
            self.error = Some(e);
        }
        // spirit-level: allow(egui-repaint-every-frame) the stream is written every frame the page is shown
        ui.ctx().request_repaint();
    }

    fn report(&self) -> FrameReport {
        self.report
    }

    fn self_perf(&mut self, run: Option<&PerfRun>) {
        let Some(run) = run else {
            self.perf = None;
            return;
        };
        match &mut self.perf {
            Some((at, Ok(lanes))) if at.run == run.run => {
                if at.counts.flushes != run.counts.flushes
                    && let Err(e) = lanes.refresh(&run.tracks)
                {
                    self.perf = Some((run.clone(), Err(e)));
                    return;
                }
                run.clone_into(at);
            }
            // a run that did not read is read again whole at its next flush
            Some((at, Err(_))) if at.run == run.run && at.counts.flushes == run.counts.flushes => {}
            _ => self.perf = Some((run.clone(), PerfLanes::open(run))),
        }
    }
}
