//! Pan, zoom, fit and pixel conversion of one view.

use core::time::Duration;

use eventfull_time::{AxisAnchor, ClockKey, FloatSecs, Rounding, Tick};
use eventfull_view::{Viewport, Window, WindowError};

use crate::{close, ns, span, view};

#[test]
fn pixels_and_ticks_convert_both_ways() {
    let v = view(0.0, 1.0);
    let vp = Viewport::new(1000.0).expect("positive");
    assert_eq!(v.tick_at_px(250.0, vp, Rounding::NearestEven), Ok(Tick(250_000_000)));
    assert!(v.px_at_tick(Tick(750_000_000), vp).is_ok_and(|px| close(px, 750.0)));
    assert_eq!(Viewport::new(0.0), None);
    assert_eq!(Viewport::new(f64::NAN), None);
}

#[test]
fn zoom_about_a_point_keeps_it_under_the_pointer() {
    let mut v = view(0.0, 1.0);
    let vp = Viewport::new(1000.0).expect("positive");
    let before = v.tick_at_px(200.0, vp, Rounding::NearestEven);
    v.zoom_about_px(200.0, 4.0, vp).expect("zooms");
    assert!(close(v.window().span().get(), 0.25));
    assert_eq!(v.tick_at_px(200.0, vp, Rounding::NearestEven), before);
    v.pan_px(500.0, vp).expect("pans");
    assert!(close(v.window().start().get(), 0.15 + 0.125));
    assert_eq!(v.zoom_about_px(0.0, 0.0, vp), Err(WindowError::NotPositive));
    assert_eq!(v.zoom(f64::NAN), Err(WindowError::NotFinite));
}

#[test]
fn a_standard_width_zooms_about_the_cursor_else_the_middle() {
    let mut v = view(0.0, 1.0);
    v.set_cursor(Some(Tick(200_000_000)));
    v.set_span(FloatSecs::of(0.1)).expect("a width in the limits");
    assert!(close(v.window().span().get(), 0.1));
    assert!(close(v.window().start().get(), 0.18), "the cursor keeps its place, a fifth in: {:?}", v.window());
    v.set_cursor(Some(Tick(900_000_000)));
    v.set_span(FloatSecs::of(0.2)).expect("a width in the limits");
    assert!(
        close(v.window().center().get(), 0.23),
        "a cursor out of the window: about the middle, {:?}",
        v.window()
    );
    assert!(
        eventfull_view::VIEW_WIDTHS.iter().all(|w| v.shows_span(w.span)),
        "every standard width on a ns clock"
    );
    let settings = eventfull_view::ViewSettings::new(FloatSecs::of(1e-3), Some(FloatSecs::of(60.0)), 2.0, 0.05).expect("settings");
    v.set_settings(settings).expect("the view takes them");
    assert!(!v.shows_span(FloatSecs::of(1e-4)));
    assert!(!v.shows_span(FloatSecs::of(3600.0)));
    let w = v.window();
    assert_eq!(v.set_span(FloatSecs::of(1e-4)), Err(WindowError::SpanOutside));
    assert_eq!(v.set_span(FloatSecs::of(f64::NAN)), Err(WindowError::NotFinite));
    assert_eq!(v.window(), w, "a refused width leaves the window");
}

#[test]
fn span_limits_hold() {
    let mut v = view(0.0, 1.0);
    v.zoom(1e30).expect("zooms");
    assert!(close(v.window().span().get(), v.settings().span_min().get()));
    v.zoom(1e-40).expect("zooms");
    assert!(close(v.window().span().get(), v.span_max().get()));
}

#[test]
fn fit_and_focus() {
    let mut v = view(0.0, 1.0);
    v.fit(span(2_000_000_000, 3_000_000_000)).expect("fits");
    let visible = v.visible().expect("in range");
    assert!(visible.start() <= Tick(2_000_000_000) && visible.end() >= Tick(3_000_000_000));
    assert!(close(v.window().span().get(), 1.1), "5 % margin each side");

    let it = crate::item(1, 4);
    v.focus(it, span(10_000_000_000, 10_000_000_100)).expect("focuses");
    assert!(close(v.window().span().get(), 1.1), "a short item keeps the zoom");
    assert_eq!(v.cursor(), Some(Tick(10_000_000_000)));
    assert_eq!(v.selection().items(), &[it]);
}

/// A view whose jumps glide over 0.3 s.
fn gliding(start_s: f64, span_s: f64) -> eventfull_view::ViewState {
    let mut v = view(start_s, span_s);
    v.set_glide_length(Duration::from_millis(300));
    v
}

/// Steps `v`'s glide by frames of 1/60 s until it arrives; how many it took.
fn settle(v: &mut eventfull_view::ViewState) -> usize {
    for frames in 1..=60 {
        if !v.glide(Duration::from_secs_f64(1.0 / 60.0)).expect("steps") {
            return frames;
        }
    }
    panic!("the glide did not arrive in 60 frames");
}

#[test]
fn a_gliding_fit_zooms_on_a_log_scale_and_lands_on_the_fit() {
    let mut v = gliding(0.0, 1.0);
    let to = span(100_000_000_000, 200_000_000_000);
    v.fit(to).expect("starts");
    assert!(v.gliding(), "under way");
    assert!(close(v.window().span().get(), 1.0), "the window moves only with frames");
    assert_eq!(v.glide(Duration::from_millis(150)), Ok(true), "half way, more frames wanted");
    // 1 s to 110 s: at half the way, eased to half too, the span is their geometric mean
    assert!(close(v.window().span().get(), 110f64.sqrt()), "{:?}", v.window());
    assert_eq!(v.glide(Duration::from_millis(200)), Ok(false), "arrived");
    let glided = v.window();
    let mut fitted = view(0.0, 1.0);
    fitted.fit(to).expect("fits");
    assert_eq!(glided, fitted.window(), "lands where a fit shows");
    assert!(!v.gliding());
}

#[test]
fn a_glide_stops_where_something_else_moves_the_window() {
    let mut v = gliding(0.0, 1.0);
    v.fit(span(100_000_000_000, 200_000_000_000)).expect("starts");
    v.glide(Duration::from_millis(100)).expect("steps");
    v.pan(FloatSecs::of(1.0)).expect("pans");
    assert!(!v.gliding(), "the pan took the window");
    let panned = v.window();
    assert_eq!(v.glide(Duration::from_millis(100)), Ok(false));
    assert_eq!(v.window(), panned, "the glide leaves it be");

    v.set_glide_length(Duration::ZERO);
    v.fit(span(0, 2_000_000_000)).expect("fits at once");
    assert!(!v.gliding(), "no time: no glide");
    assert!(close(v.window().span().get(), 2.2), "fitted at once");
}

/// TL-60: each jump of the window glides over the view's glide length and ends where it would at once; with none
/// it jumps at once.
#[test]
fn every_jump_glides_and_lands_where_it_would_at_once() {
    type Jump = fn(&mut eventfull_view::ViewState) -> Result<(), WindowError>;
    let jumps: [(&str, Jump); 6] = [
        ("width", |v| v.set_span(FloatSecs::of(0.1))),
        ("fit", |v| v.fit(span(100_000_000_000, 200_000_000_000))),
        ("centre", |v| v.centre_on(Tick(50_000_000_000))),
        ("go to", |v| v.go_to(Tick(50_000_000_000))),
        ("reveal", |v| v.reveal(span(50_000_000_000, 50_000_000_100))),
        ("focus", |v| v.focus(crate::item(1, 4), span(50_000_000_000, 80_000_000_000))),
    ];
    for (name, jump) in jumps {
        let mut at_once = view(0.0, 1.0);
        jump(&mut at_once).expect("jumps");
        assert!(!at_once.gliding(), "{name}: no glide length, no glide");
        let mut v = gliding(0.0, 1.0);
        jump(&mut v).expect("starts");
        assert!(v.gliding(), "{name}: glides");
        assert_eq!(v.window(), view(0.0, 1.0).window(), "{name}: the window moves only with frames");
        assert_eq!(v.cursor(), at_once.cursor(), "{name}: the cursor moves at once");
        let frames = settle(&mut v);
        assert!(frames > 10, "{name}: over the frames of 0.3 s, {frames}");
        assert_eq!(v.window(), at_once.window(), "{name}: lands where the jump at once does");
    }
}

/// A jump made while another glides counts from where the first ends: a width picked then a go-to keeps the width.
#[test]
fn a_jump_during_a_glide_counts_from_where_it_ends() {
    let mut v = gliding(0.0, 1.0);
    v.set_span(FloatSecs::of(0.1)).expect("starts");
    v.glide(Duration::from_millis(50)).expect("steps");
    v.go_to(Tick(50_000_000_000)).expect("starts");
    settle(&mut v);
    assert!(close(v.window().span().get(), 0.1), "the picked width: {:?}", v.window());
    assert!(
        close(v.window().center().get() + v.window().anchor().tick.0 as f64 * 1e-9, 50.0),
        "{:?}",
        v.window()
    );
    v.reveal(span(50_000_000_000, 50_000_000_100)).expect("reveals");
    assert!(!v.gliding(), "in view where the glide ended: no jump");
}

#[test]
fn far_windows_rebase_the_anchor() {
    // a 10 ns window an hour in: the anchor moves to the window so f64 offsets stay exact
    let hour = 3_600_000_000_000_i64;
    let mut v = view(0.0, 1.0);
    v.fit(span(hour, hour + 10)).expect("fits");
    assert!(v.window().anchor().tick > Tick(0), "anchor moved");
    let vp = Viewport::new(1000.0).expect("positive");
    let px = v.px_at_tick(Tick(hour + 5), vp).expect("in range");
    assert_eq!(v.tick_at_px(px, vp, Rounding::NearestEven), Ok(Tick(hour + 5)));
}

#[test]
fn another_clock_is_refused() {
    let w = Window::new(AxisAnchor::new(ClockKey(9), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(1.0)).expect("valid");
    assert_eq!(
        eventfull_view::ViewState::new(ns(), w).err(),
        Some(WindowError::ClockMismatch { expected: ClockKey(1), got: ClockKey(9) })
    );
    assert_eq!(
        Window::new(AxisAnchor::new(ClockKey(1), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(-1.0)),
        Err(WindowError::NotPositive)
    );
}

/// Far from the anchor, a target at 1 ns zoom still lands in view: the window is built on an anchor at the target.
#[test]
fn go_to_and_focus_far_from_the_anchor_show_the_target() {
    let far = Tick((1i64 << 62) + 3);
    let mut v = view(0.0, 1e-9);
    v.go_to(far).expect("goes");
    let vis = v.visible().expect("visible");
    assert!(vis.start() <= far && far < vis.end(), "go_to: {vis:?} misses {far:?}");
    assert_eq!(v.cursor(), Some(far));

    let mut v = view(0.0, 1e-9);
    v.focus(crate::item(1, 1), span(far.0, far.0 + 1)).expect("focuses");
    let vis = v.visible().expect("visible");
    assert!(vis.start() <= far && far < vis.end(), "focus: {vis:?} misses {far:?}");
}

#[test]
fn a_window_narrower_than_f64_resolves_at_its_start_is_refused() {
    let anchor = AxisAnchor::new(ClockKey(1), Tick(0));
    assert_eq!(Window::new(anchor, FloatSecs::of(1e6), FloatSecs::of(1e-12)), Err(WindowError::Unresolved));
    assert!(Window::new(anchor, FloatSecs::of(1e6), FloatSecs::of(1e-9)).is_ok());
}

#[test]
fn settings_are_checked_when_made() {
    use eventfull_view::{SettingsError, ViewSettings};
    assert_eq!(
        ViewSettings::new(FloatSecs::of(10.0), Some(FloatSecs::of(1.0)), 2.0, 0.05),
        Err(SettingsError::SpanOrder)
    );
    assert_eq!(
        ViewSettings::new(FloatSecs::of(f64::NAN), Some(FloatSecs::of(1.0)), 2.0, 0.05),
        Err(SettingsError::NotFinite)
    );
    assert_eq!(
        ViewSettings::new(FloatSecs::of(0.0), Some(FloatSecs::of(1.0)), 2.0, 0.05),
        Err(SettingsError::SpanMin)
    );
    assert_eq!(
        ViewSettings::new(FloatSecs::of(1e-9), Some(FloatSecs::of(1.0)), 1.0, 0.05),
        Err(SettingsError::ZoomStep)
    );
    assert_eq!(
        ViewSettings::new(FloatSecs::of(1e-9), Some(FloatSecs::of(1.0)), 2.0, -0.6),
        Err(SettingsError::FitMargin)
    );
    assert_eq!(
        ViewSettings::new(FloatSecs::of(1e-9), Some(FloatSecs::of(1.0)), 2.0, 0.5),
        Err(SettingsError::FitMargin)
    );
    let ok = ViewSettings::new(FloatSecs::of(1e-9), Some(FloatSecs::of(10.0)), 2.0, 0.0).expect("valid");
    let mut v = view(0.0, 100.0);
    v.set_settings(ok).expect("applies");
    assert!(close(v.window().span().get(), 10.0));
}

/// The default limit is the clock's whole range: a hundred years fit, and fits at either end of i64 clip their
/// margin instead of failing.
#[test]
fn fits_reach_the_clock_range() {
    let y100: i64 = 100 * 36525 * 864 * 1_000_000_000;
    let mut v = view(0.0, 1.0);
    v.fit(span(0, y100)).expect("fits");
    let vis = v.visible().expect("visible");
    assert!(vis.start() <= Tick(0) && vis.end() >= Tick(y100), "{vis:?}");

    let mut v = view(0.0, 1.0);
    v.fit(span(i64::MAX - 1_000_000, i64::MAX)).expect("fits at the end");
    assert_eq!(v.visible().expect("visible").end(), Tick(i64::MAX));
    v.fit(span(i64::MIN, i64::MIN + 10)).expect("fits at the start");
    assert_eq!(v.visible().expect("visible").start(), Tick(i64::MIN));
    v.fit(span(i64::MIN, i64::MAX)).expect("fits everything");
    assert!(close(v.window().span().get(), v.span_max().get()));
}

/// A shortest span longer than the clock's whole range is refused when set, not a panic later.
#[test]
fn a_shortest_span_past_the_clock_is_refused() {
    use eventfull_view::ViewSettings;
    let mut v = view(0.0, 1.0);
    let before = *v.settings();
    let s = ViewSettings::new(FloatSecs::of(1e12), None, 2.0, 0.05).expect("valid alone");
    assert_eq!(v.set_settings(s), Err(WindowError::SpanMinPastClock));
    assert_eq!(*v.settings(), before, "nothing changed");
    assert!(close(v.window().span().get(), 1.0));
}

/// Panning past the clock's last tick stops there: the window keeps showing ticks of the clock.
#[test]
fn pans_stop_at_the_clock_ends() {
    let vp = Viewport::new(1000.0).expect("positive");
    let mut v = view(0.0, 1.0);
    v.go_to(Tick(i64::MAX - 1_000_000_000)).expect("goes");
    for _ in 0..100 {
        v.pan_px(1e6, vp).expect("pans");
    }
    let vis = v.visible().expect("visible");
    assert_eq!(vis.end(), Tick(i64::MAX));
    assert!(vis.start() < vis.end(), "{vis:?}");
    assert!(v.tick_at_px(0.0, vp, Rounding::Floor).is_ok());
    for _ in 0..100 {
        v.pan_px(-1e12, vp).expect("pans");
    }
    assert_eq!(v.visible().expect("visible").start(), Tick(i64::MIN));
}

#[test]
fn a_renewed_axis_is_a_new_one_and_allocates_nothing() {
    use eventfull_view::{IdleMode, NO_SPANS, TimeAxis};
    let clock = ns();
    let vp = Viewport::new(1000.0).expect("positive");
    let mut a = TimeAxis::new(&clock, view(0.0, 1.0).window(), vp, NO_SPANS, IdleMode::Folded).expect("axis");
    for (start_s, span_s, mode) in [
        (0.5, 1.0, IdleMode::Folded),
        (2.0, 0.25, IdleMode::TrueTime),
        (-1.0, 3.0, IdleMode::Folded),
    ] {
        let w = view(start_s, span_s).window();
        let before = crate::alloc::count();
        a.renew(&clock, w, vp, NO_SPANS, mode).expect("renews");
        assert_eq!(crate::alloc::count(), before, "a renewal without idle stretches allocates nothing");
        assert_eq!(a, TimeAxis::new(&clock, w, vp, NO_SPANS, mode).expect("axis"));
    }
}
