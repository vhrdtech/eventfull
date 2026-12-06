//! A series lane's picture under a pan (TL-184): the same pixels, moved by whole pixels.
//!
//! The lane is painted without its texts, at windows a part of a point apart, as a view that follows a live run moves
//! it. Each picture is the one before moved along: no column folds other samples, no line is drawn at another part of
//! a pixel.

use egui::{LayerId, Rect, pos2, vec2};
use eventfull_time::{AxisAnchor, Tick};
use eventfull_timeline::surface::Body;
use eventfull_timeline::theme::{self, Theme};
use eventfull_view::series::{Channels, SeriesLaneInput, ValueAxisState, ValueScale};
use eventfull_view::{IdleMode, NO_SPANS, Orientation, TimeAxis, Viewport, Window};

use crate::series::phase;
use crate::{body_shape, gpu_harness, with_lanes_state};

/// The lane's body, in points.
const BODY: Rect = Rect::from_min_max(pos2(20.0, 10.0), pos2(820.0, 154.0));
/// The pixels at each end of the body left out: a column or a sample may enter or leave there.
const EDGE_PX: u32 = 8;

/// The window painted and what the frame drew.
struct State {
    start_s: f64,
    span_s: f64,
    /// The lane's pan anchor, in points along.
    anchor: f64,
    /// Columns and points laid out.
    drawn: (usize, usize),
}

fn show(ui: &mut egui::Ui, s: &mut State) {
    let theme = Theme::DARK;
    if !theme::install_fonts(ui.ctx()) {
        return;
    }
    let p = ui.ctx().layer_painter(LayerId::background());
    p.rect_filled(ui.ctx().content_rect(), 0.0, theme.colors.bg);
    let (run, track) = phase();
    let clock = run.clock();
    let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), s.start_s, s.span_s).expect("a window");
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
        value: &ValueAxisState { scale: ValueScale::Linear, fitted: None },
        cursor: None,
        hover: None,
        wrap: None,
    };
    let lane = eventfull_view::series::layout(run.chain(), track, &input).expect("a lane");
    (s.anchor, s.drawn) = (lane.pan_anchor, (lane.columns.len(), lane.points.len()));
    if let Some(shape) = body_shape(&p, &theme, (BODY, Orientation::Horizontal), (Body::Series(&lane), None, &[])) {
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
    let (builder, render_state) = gpu_harness();
    let size = vec2(BODY.right() + 20.0, BODY.bottom() + 10.0);
    let state = State { start_s, span_s, anchor: 0.0, drawn: (0, 0) };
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
