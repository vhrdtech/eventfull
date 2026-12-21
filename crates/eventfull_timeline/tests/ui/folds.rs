//! Idle stretches folded (TL-50): where no track has data between runs, the ruler shows a band with the stretch's
//! length; a click opens it, the settings switch to true time, and the cursor and a scrub cross it.

use egui::{Event, Modifiers, PointerButton, Pos2, pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use eventfull_samples::store::{SampleStore, StateRun};
use eventfull_time::{AxisAnchor, FloatSecs, Rounding, Tick, TickSpan};
use eventfull_timeline::ruler::RulerPick;
use eventfull_timeline::widget::{FOLD_AGAIN_LABEL, FOLDED_LABEL, SETTINGS_LABEL, TRUE_TIME_LABEL};
use eventfull_timeline::window::{FIT_ALL_LABEL, WIDTH_LABEL};
use eventfull_view::{IdleMode, ViewState, Viewport, Window};

use crate::widget::{State, harness_of, settle, state_of, until};

const S: i64 = 1_000_000_000;
/// Where the runs here start: past the sample run's data, whose CAN frames reach 175 s.
const A: i64 = 200 * S;

/// The sample run, then a state track's runs over 0 to 1 s and 10 to 11 s after [A]: no track has data from 1 to
/// 10 s after it. The view shows 0.5 to 11 s after it.
fn two_runs() -> State {
    let sample = SampleStore::new(5).expect("sample store");
    let runs = [
        StateRun { span: (A, A + S), items: &[(A, b"a")] },
        StateRun { span: (A + 10 * S, A + 11 * S), items: &[(A + 10 * S, b"b")] },
    ];
    sample.state_runs("gap.state", &runs).expect("two runs apart");
    shown_from(state_of(sample), 200.5, 10.5)
}

/// `state` showing `span_s` seconds from `start_s`.
fn shown_from(mut state: State, start_s: f64, span_s: f64) -> State {
    let clock = eventfull_samples::ns_clock().expect("clock");
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(start_s), FloatSecs::of(span_s)).expect("window");
    state.view = ViewState::new(clock, window).expect("view");
    state
}

fn between() -> TickSpan {
    TickSpan::new(Tick(A + S), Tick(A + 10 * S)).expect("ordered")
}

/// The ruler's fold bands, as the last frame laid them out.
fn folds(s: &State) -> Vec<(egui::Rect, TickSpan)> {
    s.picks
        .iter()
        .filter_map(|(r, p)| match p {
            RulerPick::Open(span) => Some((*r, *span)),
            RulerPick::Skip(_) => None,
        })
        .collect()
}

fn skips(s: &State) -> Vec<(egui::Rect, TickSpan)> {
    s.picks
        .iter()
        .filter_map(|(r, p)| match p {
            RulerPick::Skip(span) => Some((*r, *span)),
            RulerPick::Open(_) => None,
        })
        .collect()
}

fn press(h: &mut Harness<'_, State>, at: Pos2, pressed: bool) {
    h.event(Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    });
    h.step();
}

fn click(h: &mut Harness<'_, State>, at: Pos2) {
    h.hover_at(at);
    press(h, at, true);
    press(h, at, false);
}

/// The lanes' viewport and where along it the screen point `p` is.
fn along(h: &Harness<'_, State>, p: Pos2) -> (Viewport, f64) {
    let body = h.state().timeline.as_ref().and_then(|t| t.bodies_rect()).expect("bodies on screen");
    (Viewport::new(f64::from(body.width())).expect("positive"), f64::from(p.x - body.min.x))
}

/// The screen point along the lanes at `along`, across at `y`.
fn at_along(h: &Harness<'_, State>, along: f64, y: f32) -> Pos2 {
    let body = h.state().timeline.as_ref().and_then(|t| t.bodies_rect()).expect("bodies on screen");
    pos2(body.min.x + along as f32, y)
}

/// Two runs with nothing between them: one fold, naming the stretch between them, and the view folds only it.
#[test]
fn the_stretch_between_two_runs_folds() {
    let mut h = harness_of(two_runs());
    settle(&mut h, 8);
    let s = h.state();
    assert_eq!(
        s.view.folding().as_slice().last(),
        Some(&between()),
        "the stretch between the runs folds: {:?}",
        s.view.folding()
    );
    let [(band, span)] = folds(s)[..] else {
        panic!("one fold on the ruler: {:?}", s.picks)
    };
    assert_eq!(span, between());
    assert!(band.width() < 40.0, "a narrow band: {band:?}");
    assert!(skips(s).is_empty(), "no skip pill while folded");
}

/// A click on the band opens the stretch to true time and leaves the cursor; fold again closes it.
#[test]
fn a_click_on_a_fold_opens_it() {
    let mut h = harness_of(two_runs());
    settle(&mut h, 8);
    let [(band, _)] = folds(h.state())[..] else {
        panic!("one fold: {:?}", h.state().picks)
    };
    let cursor = h.state().view.cursor();
    click(&mut h, band.center());
    h.step();
    let s = h.state();
    assert_eq!(s.view.opened(), [between()], "the click opened the stretch");
    assert!(folds(s).is_empty(), "no band once opened: {:?}", s.picks);
    assert_eq!(s.view.cursor(), cursor, "a click on a band puts no cursor");

    h.get_by_label(SETTINGS_LABEL).click();
    h.run_steps(2);
    h.get_by_label(FOLD_AGAIN_LABEL).click();
    until(&mut h, "folded again", |s| folds(s).len() == 1);
    assert_eq!(h.state().view.opened(), [] as [TickSpan; 0]);
}

/// True time from the settings: no fold, a skip pill whose click moves the view past the stretch; folded again from
/// the settings.
#[test]
fn true_time_shows_the_stretch_and_skips_it() {
    let mut h = harness_of(two_runs());
    settle(&mut h, 8);
    h.get_by_label(SETTINGS_LABEL).click();
    h.run_steps(2);
    h.get_by_label(TRUE_TIME_LABEL).click();
    until(&mut h, "true time", |s| folds(s).is_empty() && !skips(s).is_empty());
    assert_eq!(h.state().view.idle(), IdleMode::TrueTime);
    let start = h.state().view.window().start().get();
    // the popover closes on a click outside it: the pill's click is the next one
    h.key_press(egui::Key::Escape);
    h.get_by_label(SETTINGS_LABEL).click();
    h.run_steps(2);
    let [(pill, span)] = skips(h.state())[..] else {
        panic!("one skip pill: {:?}", h.state().picks)
    };
    assert_eq!(span, between());
    click(&mut h, pill.center());
    let moved = h.state().view.window().start().get() - start;
    assert!((moved - 9.0).abs() < 1e-6, "the view moved past the 9 s stretch: {moved}");

    h.get_by_label(SETTINGS_LABEL).click();
    h.run_steps(2);
    h.get_by_label(FOLDED_LABEL).click();
    h.run_steps(2);
    assert_eq!(h.state().view.idle(), IdleMode::Folded);
}

/// A click on the lanes past the band puts the cursor on the tick under it at the scale of the time drawn; one in the
/// band puts it at the stretch's start; a drag on the ruler across the band scrubs to the tick under the pointer.
#[test]
fn the_cursor_and_a_scrub_cross_a_fold() {
    let mut h = harness_of(two_runs());
    settle(&mut h, 8);
    let [(band, _)] = folds(h.state())[..] else {
        panic!("one fold: {:?}", h.state().picks)
    };
    let track = h.state().sample.tracks[0];
    let lane_y = h.state().timeline.as_ref().and_then(|t| t.lane_rect(track)).expect("a lane").center().y;

    let past = pos2(band.max.x + 100.0, lane_y);
    click(&mut h, past);
    let (vp, a) = along(&h, past);
    let want = h.state().view.tick_at_px(a, vp, Rounding::NearestEven).expect("a tick");
    assert_eq!(h.state().view.cursor(), Some(want), "the cursor under the pointer past the band");
    assert!(want.0 > A + 10 * S, "past the stretch: {want:?}");

    click(&mut h, pos2(band.center().x, lane_y));
    assert_eq!(h.state().view.cursor(), Some(Tick(A + S)), "a click in the band: the stretch's start");

    let (from, to) = (pos2(band.min.x - 60.0, band.center().y), pos2(band.max.x + 60.0, band.center().y));
    h.hover_at(from);
    press(&mut h, from, true);
    for k in 1..=6 {
        let p = from + (to - from) * (k as f32 / 6.0);
        h.event(Event::PointerMoved(p));
        h.step();
    }
    press(&mut h, to, false);
    let (vp, a) = along(&h, to);
    let want = h.state().view.tick_at_px(a, vp, Rounding::NearestEven).expect("a tick");
    assert_eq!(h.state().view.cursor(), Some(want), "the scrub ends under the pointer past the band");
    let px = h.state().view.px_at_tick(want, vp).expect("on the axis");
    assert!((at_along(&h, px, to.y).x - to.x).abs() < 1.0, "ticks and points agree past the band");
}

/// A run being written, put from 10 s after [A] on, has written a second: the time after its newest item does not
/// fold, the stretch before it does.
#[test]
fn the_live_edge_never_folds() {
    let sample = SampleStore::new(5).expect("sample store");
    let runs = [StateRun { span: (A, A + S), items: &[(A, b"a")] }];
    sample.state_runs("gap.state", &runs).expect("a closed run");
    let mut live = sample.live_put("live.events", A + 10 * S).expect("a live run");
    live.push(1000).expect("a second of items");
    let mut h = harness_of(shown_from(state_of(sample), 200.5, 30.0));
    settle(&mut h, 8);
    let s = h.state();
    let [(_, span)] = folds(s)[..] else {
        panic!("one fold, before the live run: {:?}", s.picks)
    };
    assert_eq!(span, between(), "the stretch before the live run folds");
    let live_from = Tick(A + 10 * S);
    assert!(
        s.view.folding().as_slice().iter().all(|f| f.end() <= live_from),
        "nothing folds past the live run's start: {:?}",
        s.view.folding()
    );
    live.push(10).expect("more items");
    h.run_steps(4);
    assert_eq!(folds(h.state()).len(), 1, "new items keep the one fold");
}

/// A run being written, put without a range, owns what it has written so far; a closed run holds data later on. The
/// stretch from the live run's newest item to that data does not fold: the live run reaches on.
#[test]
fn a_live_run_reaches_on_past_its_newest_item() {
    let sample = SampleStore::new(5).expect("sample store");
    let runs = [StateRun { span: (A + 20 * S, A + 21 * S), items: &[(A + 20 * S, b"later")] }];
    sample.state_runs("gap.state", &runs).expect("a closed run later on");
    let mut live = sample.live("live.events").expect("a live run");
    live.push(10).expect("items");
    let store = std::sync::Arc::clone(&sample.store);
    store
        .put(live.run(), &[live.track], None, eventfull_store::Aborted::Refuse)
        .expect("put without a range");
    let mut h = harness_of(shown_from(state_of(sample), 150.0, 100.0));
    settle(&mut h, 8);
    assert!(folds(h.state()).is_empty(), "nothing folds after the live run: {:?}", h.state().view.folding());
    live.close().expect("closed");
    until(&mut h, "the closed run folds", |s| !folds(s).is_empty());
}

/// A run being written, put over its closed input's span as a rerun of an analysis is, owns that span alone: the
/// stretch after it folds while the run is written, as before and after it (the rerun of a bursts lane).
#[test]
fn a_live_run_put_over_a_range_stops_at_its_end() {
    let sample = SampleStore::new(5).expect("sample store");
    let runs = [
        StateRun { span: (A, A + S), items: &[(A, b"a")] },
        StateRun { span: (A + 10 * S, A + 11 * S), items: &[(A + 10 * S, b"b")] },
    ];
    sample.state_runs("gap.state", &runs).expect("two runs apart");
    let mut live = sample.live_put_over("rerun.events", (A, A + S)).expect("a live run over the first");
    live.push(10).expect("its first items");
    let mut h = harness_of(shown_from(state_of(sample), 200.5, 10.5));
    settle(&mut h, 8);
    let [(_, span)] = folds(h.state())[..] else {
        panic!("one fold while the run is written: {:?}", h.state().view.folding())
    };
    assert_eq!(span, between(), "the stretch after the run's range folds");
    let window = h.state().view.window();
    live.push(10).expect("more items");
    h.run_steps(4);
    assert_eq!(folds(h.state()).len(), 1, "new items keep the fold");
    live.close().expect("closed");
    h.run_steps(4);
    assert_eq!(folds(h.state()).len(), 1, "the close keeps the fold");
    assert_eq!(h.state().view.window(), window, "the window stays as it was");
}

/// Picks Fit all in the width menu and waits for the glide's end.
fn fit_all(h: &mut Harness<'_, State>) {
    h.get_by_label_contains(WIDTH_LABEL).click();
    h.run_steps(2);
    h.get_by_label(FIT_ALL_LABEL).click();
    h.run_steps(2);
    crate::glided(h, |s| &s.view);
}

/// The window that fits `start` to `end`, as `h`'s view would show it at once.
pub(crate) fn fitted(h: &Harness<'_, State>, start: Tick, end: Tick) -> Window {
    let mut view = h.state().view.clone();
    view.set_glide_length(std::time::Duration::ZERO);
    view.fit(TickSpan::new(start, end).expect("ordered")).expect("fits");
    view.window()
}

/// The first and last tick the sample store's own tracks own.
pub(crate) fn sampled(sample: &SampleStore) -> TickSpan {
    let timeline = sample.store.timeline().expect("the timeline");
    let every = TickSpan::new(Tick(i64::MIN), Tick(i64::MAX)).expect("ordered");
    let owned = sample.tracks.iter().flat_map(|t| timeline.coverage(*t, every).expect("the track"));
    let spans = owned.filter(|c| c.owner.is_some()).map(|c| c.span);
    spans
        .reduce(|a, b| TickSpan::new(a.start().min(b.start()), a.end().max(b.end())).expect("ordered"))
        .expect("data")
}

/// TL-139: Fit all fits where the data lies, not the frame's run, which a host lets start before the first recording
/// and end at its now.
#[test]
fn fit_all_fits_the_data_and_not_the_frames_run() {
    let mut state = two_runs();
    let start = sampled(&state.sample).start();
    state.run = TickSpan::new(Tick(-1000 * S), Tick(5000 * S));
    let mut h = harness_of(state);
    settle(&mut h, 8);
    fit_all(&mut h);
    assert_eq!(h.state().view.window(), fitted(&h, start, Tick(A + 11 * S)), "from the first data to the last");
}

/// TL-139: with a run being written, Fit all reaches on to the end of the frame's run, its now.
#[test]
fn fit_all_reaches_the_end_of_the_frames_run_while_one_is_written() {
    let sample = SampleStore::new(5).expect("sample store");
    let start = sampled(&sample).start();
    let mut live = sample.live_put("live.events", A).expect("a live run");
    live.push(1000).expect("a second of items");
    let mut state = shown_from(state_of(sample), 200.0, 1.0);
    state.run = TickSpan::new(Tick(-1000 * S), Tick(A + 7 * S));
    let mut h = harness_of(state);
    settle(&mut h, 8);
    fit_all(&mut h);
    assert_eq!(h.state().view.window(), fitted(&h, start, Tick(A + 7 * S)), "from the first data to now");
}
