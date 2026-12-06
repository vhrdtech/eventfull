//! The series lane (E4): frame 4 as kittest snapshots, in both themes and both orientations.
//!
//! Put each PNG beside the frame's: `frame4_series_h_*` ↔ `04-series-wide-*` (panels Zoomed out, Zoomed in, Change
//! of rate and of scale, N channels B); the `_v_` ones are the same lanes with time running down, as `v05-series-*`.
//! `frame4_off_range_*` adds panels frame 4 does not draw: samples a lane cannot draw, marked at its edge;
//! `frame4_cursor_*` the value at the cursor; `autorange_*` an autoranging meter's range switch on a linear and a log
//! axis (TL-45); `angle_*` a heading that wraps at ±π (TL-20).
//! The texts on them are pinned by eventfull_view's tests; these show the looks.

use crate::{gpu_harness, with_lanes};
use std::sync::OnceLock;

use egui::{Align2, LayerId, Painter, Rect, Ui, pos2, vec2};
use egui_kittest::SnapshotOptions;
use eventfull_datagen::series::{FRAME4_SPAN_S, HEADING_PARTS_S, HEADING_SPAN_S, PHASE_RATE_HZ};
use eventfull_samples::series::{SeriesRun, autorange_run, frame4_mic_run, frame4_phase_run, growing_runs, heading_run, non_finite_run};
use eventfull_time::{AxisAnchor, Tick};
use eventfull_timeline::surface::{Body, Fresh};
use eventfull_timeline::theme::{self, Theme};
use eventfull_timeline::{ruler, series};
use eventfull_view::ruler::{DateStyle, LabelFit, OffsetReference, RulerInput, RulerStyle, fmt_dur};
use eventfull_view::series::{Channels, RangeRule, SeriesLaneInput, SeriesTrack, ValueAxisState, ValueScale, Wrap};
use eventfull_view::{IdleMode, NO_SPANS, Orientation, TimeAxis, Viewport, Window};

/// The header cell, along a horizontal lane and above a vertical one.
const HEAD_H_PX: f32 = 140.0;
const HEAD_V_PX: f32 = 64.0;
/// The body's length.
const BODY_H_PX: f32 = 1320.0;
const BODY_V_PX: f32 = 600.0;
/// The lane's thickness: frame 4's 72 points across; a column of three lanes down.
const LANE_H_PX: f32 = 72.0;
const LANE_V_PX: f32 = 150.0;
/// A panel's caption, and the gap after a panel.
const CAPTION_PX: f32 = 18.0;
/// ... over a column of time down, where a caption wraps to two lines within its column.
const CAPTION_V_PX: f32 = 34.0;
const GAP: f32 = 10.0;

pub(crate) type Track = (SeriesRun, SeriesTrack);

fn open(run: SeriesRun) -> Track {
    let t = SeriesTrack::open(run.chain(), run.track()).expect("a series track");
    (run, t)
}

pub(crate) fn phase() -> &'static Track {
    static RUN: OnceLock<Track> = OnceLock::new();
    RUN.get_or_init(|| open(frame4_phase_run(4).expect("frame 4's phase run")))
}

fn mic() -> &'static Track {
    static RUN: OnceLock<Track> = OnceLock::new();
    RUN.get_or_init(|| open(frame4_mic_run().expect("frame 4's microphone run")))
}

/// The growing track opened on its first half by `rule` and refreshed on the whole run.
fn grown(rule: RangeRule) -> Track {
    let [first, whole] = growing_runs().expect("the growing runs");
    let mut t = SeriesTrack::open_with(first.chain(), first.track(), rule).expect("a series track");
    t.refresh(whole.chain()).expect("a refresh");
    (whole, t)
}

fn grown_fixed() -> &'static Track {
    static RUN: OnceLock<Track> = OnceLock::new();
    RUN.get_or_init(|| grown(RangeRule::Fixed))
}

fn grown_widened() -> &'static Track {
    static RUN: OnceLock<Track> = OnceLock::new();
    RUN.get_or_init(|| grown(RangeRule::Widen))
}

fn autorange() -> &'static Track {
    static RUN: OnceLock<Track> = OnceLock::new();
    RUN.get_or_init(|| open(autorange_run(4).expect("the autoranging meter's run")))
}

fn yaw() -> &'static Track {
    static RUN: OnceLock<Track> = OnceLock::new();
    RUN.get_or_init(|| open(heading_run().expect("the heading's run")))
}

fn non_finite() -> &'static Track {
    static RUN: OnceLock<Track> = OnceLock::new();
    RUN.get_or_init(|| open(non_finite_run().expect("a run with NaN and infinities")))
}

/// One panel of the board: its caption, track, unit, window and channels.
pub(crate) struct Panel {
    caption: &'static str,
    track: fn() -> &'static Track,
    name: &'static str,
    unit: &'static str,
    window_s: (f64, f64),
    channels: Channels,
    /// The cursor, seconds from the run's start.
    cursor_s: Option<f64>,
    /// The run's live edge, seconds from its start: its end, the cursor holding the last value up to it.
    covered_s: Option<f64>,
    /// How the value axis spaces values.
    scale: ValueScale,
    /// The range the values wrap in, for angles.
    wrap: Option<Wrap>,
    /// The opacity the segment to the window's newest sample draws at while it fades in (TL-179); None draws it whole.
    fade: Option<f32>,
}

pub(crate) const PANELS: [Panel; 4] = [
    Panel {
        caption: "Zoomed out: envelope from summaries",
        track: phase,
        name: "phase.current",
        unit: "A",
        window_s: (0.0, FRAME4_SPAN_S),
        channels: Channels::Overlay,
        cursor_s: None,
        covered_s: None,
        scale: ValueScale::Linear,
        wrap: None,
        fade: None,
    },
    Panel {
        caption: "Zoomed in: samples",
        track: phase,
        name: "phase.current",
        unit: "A",
        window_s: (14.4512, 0.003),
        channels: Channels::Overlay,
        cursor_s: None,
        covered_s: None,
        scale: ValueScale::Linear,
        wrap: None,
        fade: None,
    },
    Panel {
        caption: "Change of scale",
        track: mic,
        name: "mic.level",
        unit: "",
        window_s: (0.0, 0.09),
        channels: Channels::Auto,
        cursor_s: None,
        covered_s: None,
        scale: ValueScale::Linear,
        wrap: None,
        fade: None,
    },
    Panel {
        caption: "N channels: one lane per channel",
        track: phase,
        name: "phase.current",
        unit: "A",
        window_s: (0.0, FRAME4_SPAN_S),
        channels: Channels::Auto,
        cursor_s: None,
        covered_s: None,
        scale: ValueScale::Linear,
        wrap: None,
        fade: None,
    },
];

/// Panels past frame 4: samples that are not finite numbers, zoomed out and in; a growing track past its range.
const OFF_RANGE_PANELS: [Panel; 4] = [
    Panel {
        caption: "NaN and infinities: counted, marked at the lane's edge",
        track: non_finite,
        name: "v",
        unit: "V",
        window_s: (0.0, 20.0),
        channels: Channels::Overlay,
        cursor_s: None,
        covered_s: None,
        scale: ValueScale::Linear,
        wrap: None,
        fade: None,
    },
    Panel {
        caption: "Zoomed in: the line breaks at NaN",
        track: non_finite,
        name: "v",
        unit: "V",
        window_s: (4.99, 0.02),
        channels: Channels::Overlay,
        cursor_s: None,
        covered_s: None,
        scale: ValueScale::Linear,
        wrap: None,
        fade: None,
    },
    Panel {
        caption: "Growing past its range, fixed: clipped and marked",
        track: grown_fixed,
        name: "v",
        unit: "V",
        window_s: (0.0, 20.0),
        channels: Channels::Overlay,
        cursor_s: None,
        covered_s: None,
        scale: ValueScale::Linear,
        wrap: None,
        fade: None,
    },
    Panel {
        caption: "Growing past its range, widen: marked where it widened",
        track: grown_widened,
        name: "v",
        unit: "V",
        window_s: (0.0, 20.0),
        channels: Channels::Overlay,
        cursor_s: None,
        covered_s: None,
        scale: ValueScale::Linear,
        wrap: None,
        fade: None,
    },
];

/// Panels past frame 4: the value at the cursor, between two samples, over lanes, and on NaN.
const CURSOR_PANELS: [Panel; 3] = [
    Panel {
        caption: "The value at the cursor: between two samples",
        track: phase,
        name: "phase.current",
        unit: "A",
        window_s: (14.4512, 0.003),
        channels: Channels::Overlay,
        cursor_s: Some(14.452_51),
        covered_s: None,
        scale: ValueScale::Linear,
        wrap: None,
        fade: None,
    },
    Panel {
        caption: "Zoomed out, a lane each: the sample under the cursor",
        track: phase,
        name: "phase.current",
        unit: "A",
        window_s: (0.0, FRAME4_SPAN_S),
        channels: Channels::Auto,
        cursor_s: Some(3.0),
        covered_s: None,
        scale: ValueScale::Linear,
        wrap: None,
        fade: None,
    },
    Panel {
        caption: "On NaN",
        track: non_finite,
        name: "v",
        unit: "V",
        window_s: (14.0, 3.0),
        channels: Channels::Overlay,
        cursor_s: Some(15.5),
        covered_s: None,
        scale: ValueScale::Linear,
        wrap: None,
        fade: None,
    },
];

/// A run written up to a live edge past its last sample, the cursor at the edge: the lines end at the last sample, the
/// cursor reads the value held there; a lane each.
const HELD_PANELS: [Panel; 2] = [
    Panel {
        caption: "Live edge past the last sample",
        track: phase,
        name: "phase.current",
        unit: "A",
        window_s: (19.9985, 0.003),
        channels: Channels::Overlay,
        cursor_s: Some(20.001),
        covered_s: Some(20.001),
        scale: ValueScale::Linear,
        wrap: None,
        fade: None,
    },
    Panel {
        caption: "Live edge past the last sample, a lane each",
        track: phase,
        name: "phase.current",
        unit: "A",
        window_s: (19.9985, 0.003),
        channels: Channels::Auto,
        cursor_s: Some(20.001),
        covered_s: Some(20.001),
        scale: ValueScale::Linear,
        wrap: None,
        fade: None,
    },
];

/// TL-45: an autoranging meter's switch from milliamperes to microamperes and back, on one axis: linear, where asleep
/// is the flat line near zero it is, and log, where its swing shows; then log zoomed in on the first switch.
const AUTORANGE_PANELS: [Panel; 3] = [
    Panel {
        caption: "Autoranging meter, linear: asleep is near zero",
        track: autorange,
        name: "supply.current",
        unit: "A",
        window_s: (0.0, 20.0),
        channels: Channels::Overlay,
        cursor_s: None,
        covered_s: None,
        scale: ValueScale::Linear,
        wrap: None,
        fade: None,
    },
    Panel {
        caption: "Autoranging meter, log: asleep a few decades down",
        track: autorange,
        name: "supply.current",
        unit: "A",
        window_s: (0.0, 20.0),
        channels: Channels::Overlay,
        cursor_s: None,
        covered_s: None,
        scale: ValueScale::Log,
        wrap: None,
        fade: None,
    },
    Panel {
        caption: "Log, zoomed in on the switch to microamperes",
        track: autorange,
        name: "supply.current",
        unit: "A",
        window_s: (7.97, 0.06),
        channels: Channels::Overlay,
        cursor_s: None,
        covered_s: None,
        scale: ValueScale::Log,
        wrap: None,
        fade: None,
    },
];

/// TL-20: a robot's heading from −π to π, zoomed out, at its wobble across π, and zoomed in on a wrap.
const ANGLE_PANELS: [Panel; 3] = [
    Panel {
        caption: "Heading: a turn, a wobble across \u{3c0}, a spin, corners",
        track: yaw,
        name: "pose.yaw",
        unit: "rad",
        window_s: (0.0, HEADING_SPAN_S),
        channels: Channels::Overlay,
        cursor_s: None,
        covered_s: None,
        scale: ValueScale::Linear,
        wrap: Some(Wrap::PlusMinusPi),
        fade: None,
    },
    Panel {
        caption: "Wobbling across \u{3c0}: the band goes on from the other edge",
        track: yaw,
        name: "pose.yaw",
        unit: "rad",
        window_s: (HEADING_PARTS_S[0], 2.0),
        channels: Channels::Overlay,
        cursor_s: None,
        covered_s: None,
        scale: ValueScale::Linear,
        wrap: Some(Wrap::PlusMinusPi),
        fade: None,
    },
    Panel {
        caption: "Zoomed in: the line goes to the edge and on from the other",
        track: yaw,
        name: "pose.yaw",
        unit: "rad",
        window_s: (HEADING_PARTS_S[0], 0.4),
        channels: Channels::Overlay,
        cursor_s: None,
        covered_s: None,
        scale: ValueScale::Linear,
        wrap: Some(Wrap::PlusMinusPi),
        fade: None,
    },
];

fn len(body: Rect, o: Orientation) -> f64 {
    f64::from(match o {
        Orientation::Horizontal => body.width(),
        Orientation::Vertical => body.height(),
    })
}

fn panel(ui: &Ui, p: &Painter, theme: &Theme, o: Orientation, origin: egui::Pos2, panel: &Panel) {
    let thick = ruler::thickness(theme, RulerStyle::Compact, o);
    let (lane_px, head_px) = match o {
        Orientation::Horizontal => (LANE_H_PX, HEAD_H_PX),
        Orientation::Vertical => (LANE_V_PX, HEAD_V_PX),
    };
    let cell = |across0: f32, across: f32| match o {
        Orientation::Horizontal => (
            Rect::from_min_size(origin + vec2(0.0, across0), vec2(head_px, across)),
            Rect::from_min_size(origin + vec2(head_px, across0), vec2(BODY_H_PX, across)),
        ),
        Orientation::Vertical => (
            Rect::from_min_size(origin + vec2(across0, 0.0), vec2(across, head_px)),
            Rect::from_min_size(origin + vec2(across0, head_px), vec2(across, BODY_V_PX)),
        ),
    };
    let (rhead, rbody) = cell(0.0, thick);
    let (head, body) = cell(thick, lane_px);
    let (run, track) = (panel.track)();
    let clock = run.clock();
    let (start_s, span_s) = panel.window_s;
    let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), start_s, span_s).expect("a window");
    let axis = TimeAxis::new(clock, w, Viewport::new(len(body, o)).expect("positive"), NO_SPANS, IdleMode::TrueTime).expect("an axis");
    let tick_w = ruler::tick_width(p, theme);
    let input = RulerInput {
        style: RulerStyle::Compact,
        clock,
        cursor: None,
        selection: None,
        markers: &[],
        data: NO_SPANS,
        idle: NO_SPANS,
        reference: OffsetReference::WindowStart,
        played_from: None,
        date: DateStyle::default(),
    };
    let rl = eventfull_view::ruler::layout(&axis, &input, &LabelFit::new(o, &tick_w));
    ruler::paint(p, rbody, theme, &rl);
    let clock_name = format!("host · {}", fmt_dur((span_s * 1e9) as i128, 1_000_000_000));
    ruler::show_head(ui, p, rhead, theme, &rl, &clock_name, &mut rl.style.clone());
    p.rect_filled(head, 0.0, theme.colors.surface);
    p.text(head.left_top() + vec2(8.0, 6.0), Align2::LEFT_TOP, panel.name, theme.label_font(), theme.colors.ink);
    let input = SeriesLaneInput {
        budget: Default::default(),
        digits: eventfull_view::series::Digits::DEFAULT,
        digits_from: eventfull_view::series::DigitsFrom::Span,
        width: eventfull_view::series::NumberWidth::Natural,
        readout: eventfull_view::series::CursorReadout::Held,
        end: panel.covered_s.map(seconds),
        axis: &axis,
        clock,
        map: None,
        orientation: o,
        across_px: f64::from(lane_px),
        channels: panel.channels,
        unit: panel.unit.into(),
        names: &[],
        value: &ValueAxisState { scale: panel.scale, fitted: None },
        cursor: panel.cursor_s.map(seconds),
        hover: None,
        wrap: panel.wrap,
    };
    let lane = eventfull_view::series::layout(run.chain(), track, &input).expect("a lane");
    assert!(lane.truncated_at.is_none(), "{}: read whole", panel.caption);
    series::paint_value_axis(p, head, o, theme, &lane);
    let newest = lane.points.iter().map(|p| p.index).max();
    let fresh = panel.fade.zip(newest).map(|(alpha, from)| Fresh { from, alpha });
    crate::paint_with(p, theme, (body, o), (Body::Series(&lane), None, fresh.as_slice()));
}

/// `s` seconds from the run's start, in its nanosecond ticks.
fn seconds(s: f64) -> Tick {
    Tick((s * 1e9).round() as i64)
}

/// Each panel's thickness across, with its caption.
fn panel_across(theme: &Theme, o: Orientation) -> f32 {
    let lane = match o {
        Orientation::Horizontal => LANE_H_PX,
        Orientation::Vertical => LANE_V_PX,
    };
    CAPTION_PX + ruler::thickness(theme, RulerStyle::Compact, o) + lane + GAP
}

pub(crate) fn board(ui: &Ui, theme: &Theme, o: Orientation, panels: &[Panel]) {
    if !theme::install_fonts(ui.ctx()) {
        return;
    }
    let p = ui.ctx().layer_painter(LayerId::background());
    p.rect_filled(ui.ctx().content_rect(), 0.0, theme.colors.bg);
    for (k, pl) in panels.iter().enumerate() {
        let at = k as f32 * panel_across(theme, o);
        let (c, origin) = match o {
            Orientation::Horizontal => (pos2(4.0, at), pos2(0.0, at + CAPTION_PX)),
            Orientation::Vertical => (pos2(at + 4.0, 0.0), pos2(at, CAPTION_V_PX)),
        };
        // a caption keeps to its panel: wrapped within a column of time down, never over the next one
        let wrap = match o {
            Orientation::Horizontal => f32::INFINITY,
            Orientation::Vertical => panel_across(theme, o) - GAP - 4.0,
        };
        p.galley(c, p.layout(pl.caption.to_owned(), theme.ui_font(), theme.colors.ink, wrap), theme.colors.ink);
        panel(ui, &p, theme, o, origin, pl);
    }
}

fn snapshot(theme: &Theme, o: Orientation, name: &str, panels: &'static [Panel]) {
    snapshot_at(1.0, theme, o, name, panels);
}

/// The board's size for `panels`.
pub(crate) fn extent(theme: &Theme, o: Orientation, panels: &[Panel]) -> egui::Vec2 {
    let across = panels.len() as f32 * panel_across(theme, o);
    match o {
        Orientation::Horizontal => vec2(HEAD_H_PX + BODY_H_PX, across),
        Orientation::Vertical => vec2(across, CAPTION_V_PX + HEAD_V_PX + BODY_V_PX),
    }
}

/// At `ppp` pixels a point: the envelopes' quads where a column is a whole number of pixels wide.
fn snapshot_at(ppp: f32, theme: &Theme, o: Orientation, name: &str, panels: &'static [Panel]) {
    let theme = *theme;
    let size = extent(&theme, o, panels);
    let (builder, render_state) = gpu_harness();
    let mut h = builder
        .with_size(size)
        .with_pixels_per_point(ppp)
        .build_ui(with_lanes(render_state, move |ui| board(ui, &theme, o, panels)));
    h.run();
    h.snapshot_options(name, &SnapshotOptions::new().threshold(1.0).max_failed_pixels(60));
}

#[test]
fn frame4_series_h_light() {
    snapshot(&Theme::LIGHT, Orientation::Horizontal, "frame4_series_h_light", &PANELS);
}

#[test]
fn frame4_series_h_dark() {
    snapshot(&Theme::DARK, Orientation::Horizontal, "frame4_series_h_dark", &PANELS);
}

#[test]
fn frame4_series_v_light() {
    snapshot(&Theme::LIGHT, Orientation::Vertical, "frame4_series_v_light", &PANELS);
}

#[test]
fn frame4_series_v_dark() {
    snapshot(&Theme::DARK, Orientation::Vertical, "frame4_series_v_dark", &PANELS);
}

#[test]
fn frame4_off_range_h_light() {
    snapshot(&Theme::LIGHT, Orientation::Horizontal, "frame4_off_range_h_light", &OFF_RANGE_PANELS);
}

#[test]
fn frame4_off_range_v_dark() {
    snapshot(&Theme::DARK, Orientation::Vertical, "frame4_off_range_v_dark", &OFF_RANGE_PANELS);
}

#[test]
fn frame4_cursor_h_light() {
    snapshot(&Theme::LIGHT, Orientation::Horizontal, "frame4_cursor_h_light", &CURSOR_PANELS);
}

#[test]
fn frame4_held_h_light() {
    snapshot(&Theme::LIGHT, Orientation::Horizontal, "frame4_held_h_light", &HELD_PANELS);
}

#[test]
fn frame4_held_v_dark() {
    snapshot(&Theme::DARK, Orientation::Vertical, "frame4_held_v_dark", &HELD_PANELS);
}

#[test]
fn frame4_cursor_v_dark() {
    snapshot(&Theme::DARK, Orientation::Vertical, "frame4_cursor_v_dark", &CURSOR_PANELS);
}

#[test]
fn frame4_cursor_h_light_2x() {
    snapshot_at(2.0, &Theme::LIGHT, Orientation::Horizontal, "frame4_cursor_h_light_2x", &CURSOR_PANELS);
}

#[test]
fn frame4_series_v_dark_2x() {
    snapshot_at(2.0, &Theme::DARK, Orientation::Vertical, "frame4_series_v_dark_2x", &PANELS);
}

#[test]
fn autorange_h_light_2x() {
    snapshot_at(2.0, &Theme::LIGHT, Orientation::Horizontal, "autorange_h_light_2x", &AUTORANGE_PANELS);
}

#[test]
fn autorange_v_dark_2x() {
    snapshot_at(2.0, &Theme::DARK, Orientation::Vertical, "autorange_v_dark_2x", &AUTORANGE_PANELS);
}

#[test]
fn angle_h_light() {
    snapshot(&Theme::LIGHT, Orientation::Horizontal, "angle_h_light", &ANGLE_PANELS);
}

#[test]
fn angle_v_dark() {
    snapshot(&Theme::DARK, Orientation::Vertical, "angle_v_dark", &ANGLE_PANELS);
}

/// Least spread between a pixel's channels that tells a channel's colour from the grid's grey.
const CHROMA_MIN: u8 = 16;

/// Past a run's last sample, up to its live edge, a line lane draws nothing: no line, dashed or solid. The cursor still
/// reads the last value held there; its texts sit past the edge (TL-174).
#[test]
fn a_live_line_lane_draws_nothing_past_its_last_sample() {
    let theme = Theme::LIGHT;
    let o = Orientation::Horizontal;
    let panels = &HELD_PANELS[..1];
    let (builder, render_state) = gpu_harness();
    let mut h = builder
        .with_size(extent(&theme, o, panels))
        .build_ui(with_lanes(render_state, move |ui| board(ui, &theme, o, panels)));
    h.run();
    let img = h.render().expect("render with wgpu (software renderer is fine)");
    let panel = &HELD_PANELS[0];
    let last = (panel.track)().1.stretches().last().and_then(|s| s.last_tick()).expect("a sample");
    let (start_s, span_s) = panel.window_s;
    let x_of = |s: f64| HEAD_H_PX + ((s - start_s) / span_s * f64::from(BODY_H_PX)) as f32;
    #[expect(clippy::cast_precision_loss, reason = "a tick near 20 s in nanoseconds")]
    let (x0, x1) = (x_of(last as f64 * 1e-9), x_of(panel.covered_s.expect("held panel")));
    assert!(x1 - x0 > 100.0, "the edge lies well past the last sample: {x0} to {x1}");
    // the last sample's ring and the cursor's line left out
    let xs = (x0 + 8.0) as u32..(x1 - 4.0) as u32;
    let top = CAPTION_PX + ruler::thickness(&theme, RulerStyle::Compact, o);
    let ys = (top + 2.0) as u32..(top + LANE_H_PX - 2.0) as u32;
    // a channel's colour, however light, against the grey of the lane's grid
    let coloured = |[r, g, b, _]: [u8; 4]| r.max(g).max(b) - r.min(g).min(b) > CHROMA_MIN;
    let drawn: Vec<(u32, u32)> = xs
        .flat_map(|x| ys.clone().map(move |y| (x, y)))
        .filter(|&(x, y)| coloured(img.get_pixel(x, y).0))
        .collect();
    assert!(drawn.is_empty(), "{} pixels drawn past the last sample, first {:?}", drawn.len(), drawn.first());
}

/// The coloured pixels of a horizontal render of `panels` in the light theme over the first panel's lane, between
/// `xs` points across.
fn coloured_in(panels: &'static [Panel], xs: core::ops::Range<f32>) -> usize {
    let (theme, o) = (Theme::LIGHT, Orientation::Horizontal);
    let (builder, render_state) = gpu_harness();
    let mut h = builder
        .with_size(extent(&theme, o, panels))
        .build_ui(with_lanes(render_state, move |ui| board(ui, &theme, o, panels)));
    h.run();
    let img = h.render().expect("render with wgpu (software renderer is fine)");
    let top = CAPTION_PX + ruler::thickness(&theme, RulerStyle::Compact, o);
    let ys = (top + 2.0) as u32..(top + LANE_H_PX - 2.0) as u32;
    let coloured = |[r, g, b, _]: [u8; 4]| r.max(g).max(b) - r.min(g).min(b) > CHROMA_MIN;
    (xs.start as u32..xs.end as u32)
        .flat_map(|x| ys.clone().map(move |y| (x, y)))
        .filter(|&(x, y)| coloured(img.get_pixel(x, y).0))
        .count()
}

/// The held panel with its newest segment fading in at `alpha`, over a window of 8 sample periods about the run's end
/// at 20 s.
const fn fading(alpha: f32) -> [Panel; 1] {
    let [p, _] = HELD_PANELS;
    let period_s = 1.0 / PHASE_RATE_HZ as f64;
    [Panel {
        fade: Some(alpha),
        window_s: (20.0 - 6.0 * period_s, 8.0 * period_s),
        ..p
    }]
}

/// A new sample's segment fades in: at opacity 0 the stretch from the sample before to it draws nothing, whole it
/// draws its channels' lines (TL-179).
#[test]
fn a_fresh_segment_draws_at_its_opacity() {
    static WHOLE: [Panel; 1] = fading(1.0);
    static HIDDEN: [Panel; 1] = fading(0.0);
    let panel = &WHOLE[0];
    let last = (panel.track)().1.stretches().last().and_then(|s| s.last_tick()).expect("a sample");
    let (start_s, span_s) = panel.window_s;
    let x_of = |s: f64| HEAD_H_PX + ((s - start_s) / span_s * f64::from(BODY_H_PX)) as f32;
    #[expect(clippy::cast_precision_loss, reason = "a tick near 20 s in nanoseconds")]
    let (x0, x1) = (x_of(last as f64 * 1e-9 - 1.0 / f64::from(PHASE_RATE_HZ)), x_of(last as f64 * 1e-9));
    assert!(x1 - x0 > 20.0, "the newest segment is wide enough to look at: {x0} to {x1}");
    // the rings at its ends left out
    let xs = x0 + 6.0..x1 - 6.0;
    let whole = coloured_in(&WHOLE, xs.clone());
    assert!(whole > 20, "a segment drawn whole draws its lines: {whole} pixels");
    let hidden = coloured_in(&HIDDEN, xs);
    assert_eq!(hidden, 0, "a segment at opacity 0 draws nothing");
}
