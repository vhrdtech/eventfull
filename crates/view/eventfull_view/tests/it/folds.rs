//! Folds of idle stretches in a view (TL-50): which stretches fold, a fold opened and folded again, pan, zoom and
//! pixel conversion across a fold.

use std::sync::Arc;

use eventfull_time::{FloatSecs, Rounding, Tick};
use eventfull_view::{FOLD_ALONG_PX, IDLE_MIN_DEFAULT, IdleMode, SettingsError, Spans, ViewSettings, Viewport};

use crate::{close, ns, span, view};

const S: i64 = 1_000_000_000;

fn vp() -> Viewport {
    Viewport::new(1000.0).expect("positive")
}

/// Stretches as long as the threshold fold, shorter ones don't; a click opens one, fold all closes it again, and
/// going back to folded from true time folds every stretch.
#[test]
fn a_view_folds_its_quiet_stretches_past_the_threshold() {
    let mut v = view(0.0, 10.0);
    let long = span(2 * S, 5 * S);
    let short = span(6 * S, 6 * S + S / 5);
    v.set_quiet(&Arc::new(Spans::new([long, short])));
    assert_eq!(v.folding().as_slice(), [long], "0.2 s is under the {IDLE_MIN_DEFAULT} s threshold");
    assert_eq!(v.axis(vp()).expect("axis").folds().len(), 1, "the axis folds what the view folds");

    v.open_fold(long);
    assert_eq!(v.folding().as_slice(), [], "an opened stretch does not fold");
    assert_eq!(v.opened(), [long]);
    assert!(v.axis(vp()).expect("axis").folds().is_empty(), "the opened stretch is true time");
    v.fold_all();
    assert_eq!(v.folding().as_slice(), [long], "fold all folds it again");

    v.open_fold(long);
    v.set_idle(IdleMode::TrueTime);
    assert!(v.axis(vp()).expect("axis").folds().is_empty(), "true time folds nothing");
    v.set_idle(IdleMode::Folded);
    assert_eq!(v.opened(), [] as [eventfull_time::TickSpan; 0], "back to folded, every stretch folds");
    assert_eq!(v.folding().as_slice(), [long]);

    let lower = v.settings().with_idle_min(FloatSecs::of(0.1)).expect("a threshold");
    v.set_settings(lower).expect("the view takes it");
    assert_eq!(v.folding().as_slice(), [long, short], "a lower threshold folds the short stretch too");
    assert_eq!(ViewSettings::default().with_idle_min(FloatSecs::of(-1.0)), Err(SettingsError::IdleMin));
    assert_eq!(ViewSettings::default().with_idle_min(FloatSecs::of(f64::NAN)), Err(SettingsError::NotFinite));
}

/// The same quiet stretches given again leave the folds as they were: the axis' input keeps its identity.
#[test]
fn the_same_quiet_stretches_keep_the_folds() {
    let mut v = view(0.0, 10.0);
    let quiet = Arc::new(Spans::new([span(2 * S, 5 * S)]));
    v.set_quiet(&quiet);
    let folding = Arc::clone(v.folding());
    v.set_quiet(&Arc::new(Spans::new([span(2 * S, 5 * S)])));
    assert!(Arc::ptr_eq(&folding, v.folding()), "equal stretches keep the folds' Arc");
}

/// A pan moves time at the scale of the time drawn, a zoom keeps the tick under the pointer, and a pixel inside a
/// fold's band names the stretch's start.
#[test]
fn pan_zoom_and_pixels_cross_a_fold() {
    let mut v = view(0.0, 10.0);
    v.set_quiet(&Arc::new(Spans::new([span(2 * S, 8 * S)])));
    let a = v.axis(vp()).expect("axis");
    let [f] = a.folds() else { panic!("one fold: {:?}", a.folds()) };
    let s_per_px = 4.0 / (1000.0 - FOLD_ALONG_PX);
    assert!(close(a.s_per_px(), s_per_px), "4 s of data over the room the band leaves: {}", a.s_per_px());

    let inside = f64::midpoint(f.along0, f.along1);
    assert_eq!(v.tick_at_px(inside, vp(), Rounding::NearestEven), Ok(Tick(2 * S)), "a pixel in the band: its start");
    let at = v.px_at_tick(Tick(5 * S), vp()).expect("on the axis");
    assert!(at > f.along0 && at < f.along1, "a tick in the stretch is drawn in the band: {at}");
    let after = v.px_at_tick(Tick(9 * S), vp()).expect("on the axis");
    assert!(close(after, f.along1 + 1.0 / s_per_px), "one scale past the band: {after}");
    assert_eq!(v.tick_at_px(after, vp(), Rounding::NearestEven), Ok(Tick(9 * S)), "pixels and ticks agree past it");

    v.pan_px(100.0, vp()).expect("pans");
    assert!(close(v.window().start().get(), 100.0 * s_per_px), "a pan at the drawn scale: {:?}", v.window());

    let pointer = 900.0;
    let before = v.tick_at_px(pointer, vp(), Rounding::NearestEven).expect("a tick");
    v.zoom_about_px(pointer, 0.5, vp()).expect("zooms out");
    let back = v.px_at_tick(before, vp()).expect("on the axis");
    assert!((back - pointer).abs() <= eventfull_view::ZOOM_HOLD_PX, "the tick stays under the pointer: {back}");

    v.set_idle(IdleMode::TrueTime);
    let w = v.window();
    v.pan_px(100.0, vp()).expect("pans");
    assert!(
        close(v.window().start().get() - w.start().get(), 100.0 * w.span().get() / 1000.0),
        "true time pans by the window"
    );
}

/// A warm axis renewed over the same folds as the window pans allocates nothing.
#[test]
fn a_warm_axis_with_folds_allocates_nothing() {
    let mut v = view(0.0, 10.0);
    v.set_quiet(&Arc::new(Spans::new([span(2 * S, 5 * S), span(6 * S, 7 * S)])));
    let (mut a, clock) = (v.axis(vp()).expect("axis"), ns());
    a.renew(&clock, v.window(), vp(), v.folding(), IdleMode::Folded).expect("renews");
    v.pan(FloatSecs::of(0.25)).expect("pans");
    let before = crate::alloc::count();
    a.renew(&clock, v.window(), vp(), v.folding(), IdleMode::Folded).expect("renews");
    let allocs = crate::alloc::count() - before;
    assert_eq!(allocs, 0, "a warm renew over folds");
    assert_eq!(a.folds().len(), 2, "both stretches fold");
}
