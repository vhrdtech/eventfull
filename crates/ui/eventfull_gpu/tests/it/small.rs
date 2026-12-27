//! A small lane outside the timeline, its body drawn by [GpuLanes] (TL-377): how each of its states looks, and that its
//! body is the one the timeline draws.

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use egui::{Rect, Shape, UiBuilder, Vec2, pos2, vec2};
use egui_kittest::{Harness, SnapshotOptions};
use eventfull_core::TrackId;
use eventfull_gpu::GpuLanes;
use eventfull_samples::store::SampleStore;
use eventfull_samples::streams::{reading, write_held_readings, write_named_readings, write_readings};
use eventfull_store::LaneTrack;
use eventfull_store::StoreWriter;
use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan, Ticks};
use eventfull_timeline::lane::LaneReader;
use eventfull_timeline::small::{LaneSource, LaneState, Scale, SmallLane, Span};
use eventfull_timeline::surface::{Surface, SurfaceProvider};
use eventfull_timeline::theme::{self, Theme};
use eventfull_timeline::widget::{Frame, Timeline};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::decode::Decoders;
use eventfull_view::series::{AutoRange, SeriesLook};
use eventfull_view::{LayoutOwned, ViewState, Window};

use crate::gpu_harness;

/// Ticks between two readings.
const READING: i64 = 40;
/// Ticks between two samples of the series.
const PERIOD: Ticks = Ticks(10_000_000);
/// The time of the series both the timeline and the small lane show.
const SHOWN: (Tick, Tick) = (Tick(0), Tick(3_000_000_000));
/// Frames a lane may take to read what it shows.
const FRAMES: usize = 8;
/// Frames the timeline may take to settle.
const SETTLE_MAX: usize = 64;
/// The board's margin, and the gap between two of its lanes.
const GAP_PX: f32 = 8.0;
const WIDE: Vec2 = vec2(236.0, 40.0);
/// The readings of [held], those lost and found again, and the first of those lost for good.
const HELD: usize = 160;
const LOST: Range<usize> = 60..75;
const LOST_FROM: usize = 130;

/// One lane of the board.
struct Row {
    source: LaneSource,
    span: Span,
    scale: Scale,
    limit: Option<f64>,
    reach: Option<f64>,
    names: &'static [(f64, &'static str)],
    size: Vec2,
    refused: Option<&'static str>,
}

impl Row {
    fn new(track: TrackId, field: Option<&str>, span: Span) -> Self {
        Self {
            source: LaneSource { track: LaneTrack::of(track), field: field.map(str::to_owned) },
            span,
            scale: Scale::default(),
            limit: None,
            reach: None,
            names: &[],
            size: WIDE,
            refused: None,
        }
    }
}

/// Readings a property tells, as many as [HELD]: a current in small steps, unknown in [LOST] and from [LOST_FROM] on.
/// The run is written while its writer is held.
fn held(sample: &SampleStore) -> (StoreWriter, TrackId) {
    let current = |k: usize| 0.2 + 0.1 * (k as f32 * 0.1).sin() + 0.01 * (k as f32 * 12.99).sin();
    let is_told = |k: usize| !LOST.contains(&k) && k < LOST_FROM;
    let readings: Vec<_> = (0..HELD).map(|k| is_told(k).then(|| reading(None, current(k)))).collect();
    write_held_readings(&sample.store, "meter.held", &readings).expect("readings")
}

/// A store with a series that has a gap and readings that go below zero, and a row for each thing a lane may show.
fn rows() -> (SampleStore, StoreWriter, Vec<Row>) {
    let sample = SampleStore::short(1).expect("a store");
    let level = sample.gapped_series("meter.level", PERIOD, &[(0, 100), (2_000_000_000, 100)]).expect("a series");
    let currents = [0.12, 0.3, 0.48, 0.4, 0.2, 0.25, 0.45, 0.3];
    let readings: Vec<_> = currents.iter().map(|c| reading(None, *c)).collect();
    let (_, meter) = write_readings(&sample.store, &readings).expect("readings");
    let noise: Vec<_> = [4e-6, 2e-5, 9e-6, 1.6e-5, 1e-6, 1.2e-5, 2e-5, 7e-6].map(|c| reading(None, c)).into();
    let (_, idle) = write_named_readings(&sample.store, "meter.idle", &noise).expect("readings");
    let levels: Vec<_> = [0.0, 1.0, 1.0, 0.0, 1.0, 0.0, 0.0, 1.0].map(|c| reading(None, c)).into();
    let (_, pin) = write_named_readings(&sample.store, "pin.level", &levels).expect("readings");
    let end = Tick(READING * i64::try_from(currents.len()).expect("a few readings"));
    let (gapped, measured) = (Span::Between(SHOWN.0, SHOWN.1), Span::Between(Tick(0), end));
    let (writer, told) = held(&sample);
    let current = || Row::new(meter, Some("current"), measured);
    let level_of = |from_ms: i64, to_ms: i64| Row::new(level, None, Span::Between(Tick(from_ms * 1_000_000), Tick(to_ms * 1_000_000)));
    let rows = vec![
        current(),
        Row { scale: Scale::Fitted, ..current() },
        Row { limit: Some(0.6), ..current() },
        // noise of 20 uA is a flat line at the bottom, its values as they are
        Row { reach: Some(0.01), ..Row::new(idle, Some("current"), measured) },
        // two values with a name each
        Row {
            names: &[(0.0, "low"), (1.0, "high")],
            ..Row::new(pin, Some("current"), measured)
        },
        // below zero and a gap
        Row::new(level, None, gapped),
        // quiet: the series ended
        Row::new(level, None, Span::Between(Tick(2_500_000_000), Tick(4_000_000_000))),
        // small steps held from value to value, a gap, and a source lost for good
        Row::new(told, Some("current"), Span::Between(Tick(0), Tick(READING * 160))),
        // as wide in milliamperes as the row with the gap in amperes
        level_of(500, 650),
        // waiting: no such track
        Row::new(TrackId(u64::MAX), None, measured),
        Row::new(meter, Some("voltage"), measured),
        Row::new(meter, Some("axis"), measured),
        Row { refused: Some("Too many values are followed."), ..current() },
        Row { size: vec2(80.0, 16.0), ..current() },
        Row { size: vec2(24.0, 16.0), ..current() },
        Row {
            size: vec2(60.0, 16.0),
            ..Row::new(meter, Some("voltage"), measured)
        },
    ];
    (sample, writer, rows)
}

fn board(theme: &'static Theme, name: &str) {
    let (sample, _writer, rows) = rows();
    let height = rows.iter().map(|r| r.size.y + GAP_PX).sum::<f32>() + GAP_PX;
    let (builder, render_state) = gpu_harness::<()>();
    // a body each: a provider draws one lane a frame
    let mut lanes: Vec<GpuLanes> = Vec::new();
    let mut reader = LaneReader::new(Arc::clone(&sample.store), eventfull_samples::ns_clock().expect("clock"));
    let look = Arc::new(SeriesLook { unit: "A".to_owned(), ..SeriesLook::default() });
    let mut decoders = Decoders::default();
    decoders.set_series_looks(Arc::new(move |_: &str| Some(Arc::clone(&look))));
    reader.set_decoders(Arc::new(decoders));
    let mut h = builder.with_size(vec2(WIDE.x + 2.0 * GAP_PX, height)).build_ui(move |ui| {
        if !theme::install_fonts(ui.ctx()) {
            return;
        }
        ui.painter().rect_filled(ui.ctx().content_rect(), 0.0, theme.colors.bg);
        reader.follow(ui.ctx(), Tick(4_000_000_000));
        let mut top = GAP_PX;
        for (k, row) in rows.iter().enumerate() {
            if lanes.len() <= k {
                lanes.push(GpuLanes::new(ui.ctx(), Some(&render_state)).expect("a wgpu render state"));
            }
            let place = Rect::from_min_size(pos2(GAP_PX, top), row.size);
            top += row.size.y + GAP_PX;
            let mut ui = ui.new_child(UiBuilder::new().id_salt(k).max_rect(place));
            let lane = SmallLane::new(&row.source, "Current").span(row.span).scale(row.scale);
            let lane = lane.limit(row.limit).reach(row.reach).words(row.names).size(row.size).refused(row.refused);
            lane.show(&mut ui, &mut reader, &mut lanes[k], theme);
        }
    });
    h.run_steps(FRAMES);
    h.snapshot_options(name, &SnapshotOptions::new().threshold(1.0).max_failed_pixels(60));
}

#[test]
fn small_lanes_show_each_of_their_states_light() {
    board(&Theme::LIGHT, "small_lanes_light");
}

#[test]
fn small_lanes_show_each_of_their_states_dark() {
    board(&Theme::DARK, "small_lanes_dark");
}

/// Draws through the lanes it holds, and keeps where the last body was drawn.
struct Placed {
    lanes: GpuLanes,
    body: Rc<Cell<Rect>>,
}

impl SurfaceProvider for Placed {
    fn begin(&mut self) {
        self.lanes.begin();
    }
    fn surface(&mut self, theme: &Theme, surface: &Surface<'_>) {
        self.body.set(surface.rect);
        self.lanes.surface(theme, surface);
    }
    fn finish(&mut self) -> Option<Shape> {
        self.lanes.finish()
    }
    fn moved(&mut self, offset: Vec2) -> Option<Shape> {
        self.lanes.moved(offset)
    }
}

/// The pixels of `body` in the last frame of `h` that have a colour: the line's, not the greys of texts and grid lines.
fn coloured<S>(h: &mut Harness<'_, S>, body: Rect) -> Vec<bool> {
    let ppp = h.ctx.pixels_per_point();
    let img = h.render().expect("render with wgpu (software renderer is fine)");
    let px = |v: f32| (v * ppp).round() as u32;
    let (x0, y0) = (px(body.left()), px(body.top()));
    let (across, down) = (px(body.width()), px(body.height()));
    (0..down)
        .flat_map(|y| (0..across).map(move |x| (x0 + x, y0 + y)))
        .map(|(x, y)| {
            let [r, g, b, _] = img.get_pixel(x, y).0;
            r.max(g).max(b) - r.min(g).min(b) > 40
        })
        .collect()
}

/// The body of `track` on the timeline over [SHOWN]: its rect, and its coloured pixels.
fn on_the_timeline(sample: &SampleStore, track: TrackId) -> (Rect, Vec<bool>) {
    struct State {
        timeline: Option<Timeline>,
        lanes: Option<GpuLanes>,
        view: ViewState,
        layout: LayoutOwned,
    }
    let clock = eventfull_samples::ns_clock().expect("clock");
    let span_s = (SHOWN.1.0 - SHOWN.0.0) as f64 * 1e-9;
    let window = Window::new(AxisAnchor::new(clock.key(), SHOWN.0), FloatSecs::of(0.0), FloatSecs::of(span_s)).expect("window");
    let mut layout = LayoutOwned::new("small");
    let lane = layout.lane_mut(track);
    (lane.pinned, lane.auto_range, lane.with_zero) = (true, AutoRange::MinMax, true);
    let state = State {
        timeline: None,
        lanes: None,
        view: ViewState::new(clock, window).expect("view"),
        layout,
    };
    let (builder, render_state) = gpu_harness();
    let store = Arc::clone(&sample.store);
    let size = vec2(900.0, 600.0);
    let mut h = builder.with_size(size).with_step_dt(1.0 / 60.0).build_ui_state(
        move |ui, s: &mut State| {
            if !theme::install_fonts(ui.ctx()) {
                return;
            }
            let lanes = s
                .lanes
                .get_or_insert_with(|| GpuLanes::new(ui.ctx(), Some(&render_state)).expect("a wgpu render state"));
            let timeline = s.timeline.get_or_insert_with(|| Timeline::new(Arc::clone(&store), ui.ctx(), &s.view));
            let frame = Frame {
                title: "small",
                clock_name: "host · 1 ns",
                markers: &[],
                run: TickSpan::new(SHOWN.0, SHOWN.1),
                narrow_ruler: NarrowRuler::AsSet,
            };
            let rect = Rect::from_min_size(pos2(0.0, 0.0), size);
            timeline
                .show(ui, rect, &Theme::LIGHT, &mut s.view, &mut s.layout, &frame, Some(lanes))
                .expect("a frame");
        },
        state,
    );
    let settled = (0..SETTLE_MAX).any(|_| {
        h.step();
        h.state().timeline.as_ref().is_some_and(Timeline::settled)
    });
    assert!(settled, "the timeline settles");
    h.run_steps(30);
    let body = h.state().timeline.as_ref().and_then(|t| t.lane_rect(track)).expect("the lane on screen");
    let pixels = coloured(&mut h, body);
    (body, pixels)
}

/// The body of a small lane of `track` over [SHOWN], as large as `body`: its coloured pixels.
fn small(sample: &SampleStore, track: TrackId, body: Vec2) -> Vec<bool> {
    let source = LaneSource { track: LaneTrack::of(track), field: None };
    small_of(sample, source, SHOWN, body)
}

/// As [small], the lane of `source` over `shown`.
fn small_of(sample: &SampleStore, source: LaneSource, shown: (Tick, Tick), body: Vec2) -> Vec<bool> {
    let drawn = Rc::new(Cell::new(Rect::ZERO));
    let size = Rc::new(Cell::new(vec2(body.x + 60.0, body.y)));
    let (builder, render_state) = gpu_harness::<()>();
    let mut reader = LaneReader::new(Arc::clone(&sample.store), eventfull_samples::ns_clock().expect("clock"));
    let mut provider: Option<Placed> = None;
    let (seen, asked) = (Rc::clone(&drawn), Rc::clone(&size));
    let mut h = builder.with_size(vec2(body.x + 200.0, body.y + 40.0)).build_ui(move |ui| {
        if !theme::install_fonts(ui.ctx()) {
            return;
        }
        let theme = Theme::LIGHT;
        ui.painter().rect_filled(ui.ctx().content_rect(), 0.0, theme.colors.bg);
        let provider = provider.get_or_insert_with(|| Placed {
            lanes: GpuLanes::new(ui.ctx(), Some(&render_state)).expect("a wgpu render state"),
            body: Rc::clone(&seen),
        });
        reader.follow(ui.ctx(), shown.1);
        let place = Rect::from_min_size(pos2(10.0, 10.0), asked.get());
        let mut ui = ui.new_child(UiBuilder::new().max_rect(place));
        let lane = SmallLane::new(&source, "Level").span(Span::Between(shown.0, shown.1)).size(asked.get());
        let answer = lane.show(&mut ui, &mut reader, provider, &theme);
        assert!(!matches!(answer.state, LaneState::Failed(_)), "{:?}", answer.state);
    });
    h.run_steps(FRAMES);
    // the strip of the two values takes its width off the lane: the lane grows until its body is the timeline's
    size.set(size.get() + vec2(body.x - drawn.get().width(), 0.0));
    h.run_steps(FRAMES);
    assert!((drawn.get().width() - body.x).abs() < 0.01, "{:?} against {body:?}", drawn.get());
    coloured(&mut h, drawn.get())
}

/// One track, span and size, drawn by the timeline and by the widget: the same line, gap and edges, pixel for pixel but
/// for the timeline's own marks.
#[test]
fn a_small_lane_draws_the_body_the_timeline_draws() {
    let sample = SampleStore::short(1).expect("a store");
    let track = sample.gapped_series("meter.level", PERIOD, &[(0, 100), (2_000_000_000, 100)]).expect("a series");
    let (body, timeline) = on_the_timeline(&sample, track);
    let small = small(&sample, track, body.size());
    let line = timeline.iter().filter(|c| **c).count();
    assert!(line > 200, "the timeline draws the line: {line} pixels");
    assert_eq!(timeline.len(), small.len());
    let other = timeline.iter().zip(&small).filter(|(a, b)| a != b).count();
    assert!(other * 100 <= line, "{other} of {line} pixels differ");
}

/// The rows of the coloured pixels in column `x` of `pixels`, `width` across: the first and the last.
fn drawn_in(pixels: &[bool], width: usize, x: usize) -> Option<(usize, usize)> {
    let mut rows = pixels.chunks(width).enumerate().filter(|(_, row)| row.get(x) == Some(&true)).map(|(y, _)| y);
    let first = rows.next()?;
    Some((first, rows.next_back().unwrap_or(first)))
}

/// A number held from reading to reading, about a point each: one connected line, and none where its source was lost.
#[test]
fn small_steps_are_one_line_that_ends_where_the_source_was_lost() {
    let sample = SampleStore::short(1).expect("a store");
    let (_writer, track) = held(&sample);
    let source = LaneSource { track: LaneTrack::of(track), field: Some("current".to_owned()) };
    let end = Tick(READING * i64::try_from(HELD).expect("a few readings"));
    // over and under a point a reading: a line through each, and columns
    for width in [184_usize, 88] {
        let pixels = small_of(&sample, source.clone(), (Tick(0), end), vec2(width as f32, 40.0));
        let column = |k: usize| k * width / HELD;
        for (from, to) in [(0, LOST.start), (LOST.end, LOST_FROM)] {
            let mut before: Option<(usize, usize)> = None;
            for x in column(from) + 2..column(to) - 2 {
                let now = drawn_in(&pixels, width, x).unwrap_or_else(|| panic!("a hole at {x} of {width}"));
                if let Some(b) = before {
                    assert!(now.0 <= b.1 + 1 && b.0 <= now.1 + 1, "a break at {x} of {width}: {b:?}, {now:?}");
                }
                before = Some(now);
            }
        }
        for x in (column(LOST.start) + 3..column(LOST.end) - 3).chain(column(LOST_FROM) + 3..width) {
            assert_eq!(drawn_in(&pixels, width, x), None, "nothing was measured at {x} of {width}");
        }
    }
}
