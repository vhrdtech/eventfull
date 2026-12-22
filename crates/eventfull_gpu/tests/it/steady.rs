//! A series lane's picture under a pan (TL-184): the same pixels, moved by whole pixels.
//!
//! The lane is painted without its texts, at windows a part of a point apart, as a view that follows a live run moves
//! it. Each picture is the one before moved along: no column folds other samples, no line is drawn at another part of
//! a pixel.

use egui::{LayerId, Rect, pos2, vec2};
use eventfull_time::{AxisAnchor, FloatSecs, Tick};
use eventfull_timeline::surface::Body;
use eventfull_timeline::theme::{self, Theme};
use eventfull_view::series::{Channels, SeriesLaneInput, ValueAxisState, ValueScale};
use eventfull_view::{IdleMode, NO_SPANS, Orientation, TimeAxis, Viewport, Window};

use crate::series::{Track, phase};
use crate::{body_shape, gpu_harness, with_lanes_state};

/// The lane's body, in points.
const BODY: Rect = Rect::from_min_max(pos2(20.0, 10.0), pos2(820.0, 154.0));
/// The pixels at each end of the body left out: a column or a sample may enter or leave there.
const EDGE_PX: u32 = 8;

/// The window painted and what the frame drew.
struct State {
    track: fn() -> &'static Track,
    start_s: f64,
    span_s: f64,
    /// The lane's pan anchor, in points along.
    anchor: f64,
    /// Columns and points laid out.
    drawn: (usize, usize),
    /// The points a followed frame moves the samples, which the lane's dots answer to (TL-197).
    moved_px: f64,
    /// Whether the lane is drawn without its dots whatever the pan.
    plain: bool,
}

fn show(ui: &mut egui::Ui, s: &mut State) {
    let theme = Theme::DARK;
    if !theme::install_fonts(ui.ctx()) {
        return;
    }
    let p = ui.ctx().layer_painter(LayerId::background());
    p.rect_filled(ui.ctx().content_rect(), 0.0, theme.colors.bg);
    let (run, track) = (s.track)();
    let clock = run.clock();
    let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(s.start_s), FloatSecs::of(s.span_s)).expect("a window");
    let vp = Viewport::new(f64::from(BODY.width())).expect("positive");
    let axis = TimeAxis::new(clock, w, vp, NO_SPANS, IdleMode::TrueTime).expect("an axis");
    let input = SeriesLaneInput {
        budget: Default::default(),
        digits: eventfull_view::series::Digits::DEFAULT,
        digits_from: eventfull_view::series::DigitsFrom::Span,
        width: eventfull_view::series::NumberWidth::Natural,
        readout: eventfull_view::series::CursorReadout::Held,
        end: None,
        axis: &axis,
        clock,
        map: None,
        orientation: Orientation::Horizontal,
        across_px: f64::from(BODY.height()),
        channels: Channels::Auto,
        unit: "A".into(),
        names: &[],
        value: &ValueAxisState { scale: ValueScale::Linear, ..ValueAxisState::default() },
        cursor: None,
        hover: None,
        wrap: None,
    };
    let mut lane = eventfull_view::series::layout(run.chain(), track, &input).expect("a lane");
    lane.hide_moving_dots(s.moved_px);
    lane.dots &= !s.plain;
    (s.anchor, s.drawn) = (lane.pan_anchor, (lane.columns.len(), lane.points.len()));
    if let Some(shape) = body_shape(&p, &theme, (BODY, Orientation::Horizontal), (Body::Series(&lane), None)) {
        p.add(shape);
    }
}

/// The pixels of `after` that differ from `before` moved `shift` pixels back along, within the body at `ppp`, and the
/// pixels with ink among those compared. A step of colour up to `faint` is no difference: the dashed zero lines
/// stay where they are.
fn moved(before: &image::RgbaImage, after: &image::RgbaImage, shift: u32, ppp: f32, faint: u8) -> (usize, usize) {
    let px = |v: f32| (v * ppp).round() as u32;
    let (x0, x1) = (px(BODY.left()) + EDGE_PX, px(BODY.right()) - EDGE_PX - shift);
    let bg = *after.get_pixel(1, 1);
    let far = |a: &image::Rgba<u8>, b: &image::Rgba<u8>| a.0.iter().zip(b.0).any(|(a, b)| a.abs_diff(b) > faint);
    let (mut differ, mut ink) = (0, 0);
    for y in px(BODY.top())..px(BODY.bottom()) {
        for x in x0..x1 {
            let (a, b) = (before.get_pixel(x + shift, y), after.get_pixel(x, y));
            differ += usize::from(far(a, b));
            ink += usize::from(far(b, &bg));
        }
    }
    (differ, ink)
}

/// Pans the lane over `span_s` seconds by parts of a point and compares each picture with the one before.
fn pans(ppp: f32, (start_s, span_s): (f64, f64), envelope: bool) {
    pans_of(phase, ppp, (start_s, span_s), envelope);
}

/// [pans] over the lane of `track`.
fn pans_of(track: fn() -> &'static Track, ppp: f32, (start_s, span_s): (f64, f64), envelope: bool) {
    let (builder, render_state) = gpu_harness();
    let size = vec2(BODY.right() + 20.0, BODY.bottom() + 10.0);
    let state = State {
        track,
        start_s,
        span_s,
        anchor: 0.0,
        drawn: (0, 0),
        moved_px: 0.0,
        plain: false,
    };
    let mut h = builder
        .with_size(size)
        .with_pixels_per_point(ppp)
        .build_ui_state(with_lanes_state(render_state, show), state);
    h.run();
    let (columns, points) = h.state().drawn;
    assert_eq!((columns > 0, points > 0), (envelope, !envelope), "{columns} columns, {points} points");
    let theme = Theme::DARK;
    let faint = theme
        .colors
        .grid
        .to_array()
        .iter()
        .zip(theme.colors.bg.to_array())
        .map(|(a, b)| a.abs_diff(b))
        .max()
        .unwrap_or(0)
        + 2;
    let at = |anchor: f64| ((f64::from(BODY.left()) + anchor) * f64::from(ppp)).round();
    let mut before = (h.render().expect("a picture"), h.state().anchor);
    let (mut jumps, mut moved_px) = (Vec::new(), 0.0);
    // a 60 Hz frame of a followed live run moves the window by some points and a part of one
    for (k, by_pt) in [1.302, 1.226, 0.37, 0.5, 2.71, 0.049, 1.532, 0.93].into_iter().enumerate() {
        h.state_mut().start_s += by_pt * span_s / f64::from(BODY.width());
        h.run();
        let after = (h.render().expect("a picture"), h.state().anchor);
        let shift = at(before.1) - at(after.1);
        moved_px += shift;
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a few pixels, forward")]
        let (differ, ink) = moved(&before.0, &after.0, shift as u32, ppp, faint);
        assert!(ink > 500, "pan {k}: the lane is drawn, {ink} pixels of ink");
        if differ > 0 {
            jumps.push(format!("pan {k} by {by_pt} points: {differ} of {ink} drawn pixels differ, moved {shift} px"));
        }
        before = after;
    }
    assert!(jumps.is_empty(), "the picture changed under a pan at {ppp}x:\n{}", jumps.join("\n"));
    assert!((moved_px - 8.609 * f64::from(ppp)).abs() <= 1.0, "moved {moved_px} px in all at {ppp}x");
}

/// A zoomed-out lane's envelopes under pans by parts of a point: each picture is the one before, moved by whole pixels.
#[test]
fn a_pan_moves_an_envelope_s_picture_and_changes_none_of_it() {
    pans(1.0, (4.0, 2.0), true);
    pans(2.0, (4.0, 2.0), true);
}

/// The same for a zoomed-in lane's lines through its samples.
#[test]
fn a_pan_moves_a_line_s_picture_and_changes_none_of_it() {
    pans(1.0, (14.4512, 0.003), false);
    pans(2.0, (14.4512, 0.003), false);
}

/// A slow track: 50 samples a second that hold their value for a while, step and ramp, as a command or a sensor read
/// every 20 ms does.
fn slow() -> &'static Track {
    static RUN: std::sync::OnceLock<Track> = std::sync::OnceLock::new();
    RUN.get_or_init(|| {
        let values: Vec<f32> = (0..2_000u16)
            .map(|i| match (i / 7) % 4 {
                0 => 0.0,
                1 => 4.5,
                2 => f32::from(i % 7) * 0.4 - 1.0,
                _ => -2.0,
            })
            .collect();
        let clock = eventfull_samples::ns_clock().expect("a clock");
        let run = eventfull_samples::series::floats_run(clock, "slow", 1, 50, &values).expect("the slow run");
        let t = eventfull_view::series::SeriesTrack::open(run.chain(), run.track()).expect("a series track");
        (run, t)
    })
}

/// A zoomed-in slow lane: a dot on each sample, flat stretches between steps; each picture is the one before, moved.
#[test]
fn a_pan_moves_a_slow_lane_s_dots_and_lines_and_changes_none_of_them() {
    for ppp in [1.0, 1.25, 1.5, 2.0] {
        pans_of(slow, ppp, (10.0371, 0.5), false);
    }
}

/// The slow lane at `ppp` over 0.5 s, drawn as under a followed pan of `moved_px` points a frame, or without its dots.
fn slow_picture(ppp: f32, moved_px: f64, plain: bool) -> image::RgbaImage {
    let (builder, render_state) = gpu_harness();
    let size = vec2(BODY.right() + 20.0, BODY.bottom() + 10.0);
    let state = State {
        track: slow,
        start_s: 10.0371,
        span_s: 0.5,
        anchor: 0.0,
        drawn: (0, 0),
        moved_px,
        plain,
    };
    let mut h = builder
        .with_size(size)
        .with_pixels_per_point(ppp)
        .build_ui_state(with_lanes_state(render_state, show), state);
    h.run();
    assert!(h.state().drawn.1 > 0, "the slow lane draws lines through its samples");
    h.render().expect("a picture")
}

/// The pixels of two pictures of one size that differ.
fn differ(a: &image::RgbaImage, b: &image::RgbaImage) -> usize {
    a.pixels().zip(b.pixels()).filter(|(a, b)| a != b).count()
}

/// A followed pan that moves a slow lane by most of its samples' spacing each frame leaves its dots out (TL-197): the
/// eye matches each dot with the one behind it, and the dots seem to crawl back. The picture is then the line alone;
/// at rest and under a pan of less than half the spacing every sample keeps its dot.
#[test]
fn a_fast_followed_pan_leaves_a_slow_lane_s_dots_out() {
    // 50 samples a second over 0.5 s: a sample every 20 ms is 32 points apart
    let spacing = 0.02 / 0.5 * f64::from(BODY.width());
    for ppp in [1.0, 1.5] {
        let line = slow_picture(ppp, 0.0, true);
        let at_rest = differ(&slow_picture(ppp, 0.0, false), &line);
        assert!(at_rest > 500, "at {ppp}x a lane at rest draws its dots: {at_rest} pixels over the line alone");
        let slow_pan = differ(&slow_picture(ppp, 0.4 * spacing, false), &line);
        assert_eq!(slow_pan, at_rest, "at {ppp}x a pan of 0.4 of the spacing keeps the dots");
        // a 60 Hz frame of a run followed in real time moves 20 ms samples by 16.7 ms
        let fast = differ(&slow_picture(ppp, 0.83 * spacing, false), &line);
        assert_eq!(fast, 0, "at {ppp}x a pan of 0.83 of the spacing a frame draws the line alone: {fast} pixels differ");
    }
}
