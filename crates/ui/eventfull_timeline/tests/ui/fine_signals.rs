//! Banks of digital signals whose run ticks finer than the view's clock (TL-394, TL-396): three edges inside one tick of
//! the view stand at their places, are three stops, and have their levels between them, in lanes, folded scopes and an
//! app's own lanes; a free click lands on the bank's ticks.

use egui::{Key, PointerButton, pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use eventfull_core::{RunId, TrackId};
use eventfull_samples::HOST;
use eventfull_samples::logic::write_mapped;
use eventfull_samples::store::SampleStore;
use eventfull_signal_view::{LogicLane, Look, ValueStyle};
use eventfull_store::Aborted;
use eventfull_time::{AxisAnchor, Clock, ClockKey, ClockMap, ClockSpan, FloatSecs, MapSegment, Moment, Ratio64, Tick, TickSpan};
use eventfull_timeline::signals::{SignalLane, SignalSource};
use eventfull_timeline::widget::Timeline;
use eventfull_view::{GroupKeyOwned, MomentSpan, ViewState, Window};
use exact_units::Magnitude;

use crate::widget::{State, card_up, harness_of, settle, state_of};

/// The edges' places inside one tick of the view's clock, in thousandths of it.
const INSIDE: [i64; 3] = [200, 500, 800];

/// A bank's clock: its ticks in one of the view's, and the view's tick that holds the edges.
#[derive(Debug, Clone, Copy)]
struct Fine {
    parts: u32,
    at: i64,
}

/// A bank of 1 ps some microseconds in, and one of 1 fs after 2 h 30 min, near the end of what its clock counts.
const BOTH: [Fine; 2] = [Fine { parts: 1_000, at: 4_321 }, Fine { parts: 1_000_000, at: 9_000_000_000_000 }];

fn clock(key: u64, parts: u32) -> Clock {
    let rate = Magnitude::ratio(1_000_000_000 * u64::from(parts), 1);
    eventfull_samples::clock(ClockKey(key), rate, &format!("simulation {key}")).expect("a clock")
}

fn segment(a0: i64, a1: Option<i64>, b0: i64, parts: u32) -> MapSegment {
    let slope = Ratio64::new(1, parts.into()).expect("a rate");
    MapSegment::new(Tick(a0), a1.map(Tick), Tick(b0), slope, 0).expect("a segment")
}

fn map(key: u64, segments: Vec<MapSegment>) -> ClockMap {
    ClockMap::new(ClockKey(key), HOST, segments).expect("a map")
}

impl Fine {
    fn tick(self, thousandths: i64) -> i64 {
        self.at * i64::from(self.parts) + thousandths * i64::from(self.parts) / 1_000
    }

    fn place(self, thousandths: i64) -> Moment {
        Moment::new(Tick(self.at), thousandths.unsigned_abs().into(), 1_000).expect("a fraction")
    }

    /// Writes the bank on the clock `key`, a signal with the edges and a still one.
    fn write(self, sample: &SampleStore, key: u64) -> (RunId, TrackId) {
        let map = map(key, vec![segment(0, None, 0, self.parts)]);
        let edges = INSIDE.map(|k| self.tick(k));
        let of = (&clock(key, self.parts), &map);
        write_mapped(&sample.store, of, &[&edges, &[]], Tick(self.tick(5_000))).expect("the bank's run")
    }

    /// The bank shown, the window of 3 ns from 1 ns before the tick with the edges on.
    fn shown(self) -> (Harness<'static, State>, String) {
        let sample = SampleStore::new(9).expect("sample store");
        let (_, track) = self.write(&sample, 0xF1);
        (shown(sample, self.at, 3.0), id(track, 0))
    }
}

fn id(track: TrackId, signal: u32) -> String {
    format!("bank:{:016x}:{signal}", track.0)
}

/// The timeline over `sample` without its tracks' lanes, the window of `span_ns` from 1 ns before tick `at` on.
fn shown(sample: SampleStore, at: i64, span_ns: f64) -> Harness<'static, State> {
    let tracks = sample.tracks;
    let mut state = state_of(sample);
    for t in tracks {
        state.layout.lane_mut(t).hidden = true;
    }
    state.view = view(&state.view, (at, -1e-9, span_ns * 1e-9));
    let mut h = harness_of(state);
    h.ctx.all_styles_mut(|s| s.interaction.tooltip_delay = 0.0);
    settle(&mut h, 8);
    h
}

/// A view on the clock of `like`, over the seconds after tick `at`.
fn view(like: &ViewState, (at, from, span): (i64, f64, f64)) -> ViewState {
    let clock = like.clock().clone();
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(at)), FloatSecs::of(from), FloatSecs::of(span));
    ViewState::new(clock, window.expect("a window")).expect("a view")
}

fn timeline<'h>(h: &'h Harness<'_, State>) -> &'h Timeline {
    h.state().timeline.as_ref().expect("shown once")
}

fn with_lane<R>(h: &mut Harness<'_, State>, id: &str, f: impl FnOnce(&LogicLane) -> R) -> R {
    let t = h.state_mut().timeline.as_mut().expect("shown once");
    f(t.view_mut(id).and_then(|v| v.logic()).expect("a lane of signals"))
}

fn rect(h: &Harness<'_, State>, id: &str) -> egui::Rect {
    timeline(h).view_lane_rect(id).expect("on screen")
}

/// Where the lane's level `look` begins, each time, in nanoseconds from the window's start, over a window of `span_ns`.
fn begins(h: &mut Harness<'_, State>, id: &str, (row, look, span_ns): (usize, Look, f64)) -> Vec<f64> {
    let width = f64::from(rect(h, id).width());
    with_lane(h, id, |l| {
        let of = l.pieces().iter().filter(|p| p.row == row && p.look == look);
        of.map(|p| p.along0 / width * span_ns).collect()
    })
}

/// Whether `got` are the places `exact`, to a point of 300 or more in the window of 3 ns.
fn are_near(got: &[f64], exact: &[f64]) -> bool {
    got.len() == exact.len() && got.iter().zip(exact).all(|(a, b)| (a - b).abs() < 0.01)
}

fn click(h: &mut Harness<'_, State>, at: egui::Pos2) {
    h.hover_at(at);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        h.step();
    }
}

#[test]
fn a_banks_edges_inside_a_tick_stand_at_their_places() {
    for f in BOTH {
        let (mut h, lane) = f.shown();
        let highs = begins(&mut h, &lane, (0, Look::High, 3.0));
        assert!(are_near(&highs, &[1.2, 1.8]), "{highs:?} of {f:?}");
        let lows = begins(&mut h, &lane, (0, Look::Low, 3.0));
        assert!(are_near(&lows, &[0.0, 1.5]), "{lows:?} of {f:?}");
        assert!(
            !timeline(&h).lanes().groups.iter().any(|g| !g.main && !g.entries.is_empty()),
            "on the view's own axis"
        );
    }
}

#[test]
fn a_banks_lane_names_the_level_between_two_edges() {
    for f in BOTH {
        let (mut h, lane) = f.shown();
        for (k, level) in [(100, "0"), (350, "1"), (650, "0"), (900, "1")] {
            h.state_mut().view.set_cursor_moment(Some(f.place(k)));
            settle(&mut h, 2);
            assert_eq!(with_lane(&mut h, &lane, |l| l.at_cursor(0).to_owned()), level, "{k} thousandths in, {f:?}");
        }
    }
}

#[test]
fn a_banks_edges_inside_a_tick_are_stops() {
    for f in BOTH {
        let (mut h, lane) = f.shown();
        h.state_mut().view.set_cursor(Some(Tick(f.at)));
        let r = rect(&h, &lane);
        h.hover_at(pos2(r.right() - 8.0, r.center().y));
        settle(&mut h, 2);
        let on = INSIDE.map(|k| (Key::CloseBracket, k));
        for (key, k) in on.into_iter().chain([(Key::OpenBracket, 500), (Key::OpenBracket, 200)]) {
            h.key_press(key);
            h.step();
            assert_eq!(h.state().view.cursor_moment(), Some(f.place(k)), "{key:?} of {f:?}");
        }
    }
}

/// A click on a level selects it from edge to edge, to the last digit; the card says what it is.
#[test]
fn a_level_of_a_fine_bank_is_selected_exactly() {
    for (f, since) in BOTH.into_iter().zip([
        "since 0:00:00.000\u{2009}004\u{2009}321\u{2009}200",
        "since 2:30:00.000\u{2009}000\u{2009}000\u{2009}200",
    ]) {
        let (mut h, lane) = f.shown();
        let r = rect(&h, &lane);
        let inside = pos2(r.left() + r.width() * (1.35 / 3.0), r.center().y);
        h.hover_at(inside);
        card_up(&mut h);
        assert!(h.query_by_label_contains("block_0.s0").is_some(), "the card names the signal");
        assert!(h.query_by_label_contains(since).is_some(), "the card says the edge's place to the last digit");
        click(&mut h, inside);
        settle(&mut h, 2);
        let range = h.state().view.selection().range_moments();
        assert_eq!(range, MomentSpan::new(f.place(200), f.place(500)), "{f:?}");
    }
}

/// With nothing but the bank shown, a click between two nanoseconds lands on a tick of the bank that the zoom tells apart.
#[test]
fn a_free_click_lands_on_a_tick_of_the_bank() {
    let ps = BOTH[0];
    let (mut h, lane) = ps.shown();
    for is_folded in [false, true] {
        let to = view(&h.state().view, (ps.at, 0.1e-9, 0.2e-9));
        let at = rect(&h, &lane).center();
        h.state_mut().view = to;
        h.state_mut()
            .layout
            .set_collapsed(&GroupKeyOwned::Path { segments: vec!["mapped".into(), "block_0".into()] }, is_folded);
        settle(&mut h, 60);
        // below every lane where the scope is folded: the whole area takes clicks
        let y = if is_folded { at.y + 40.0 } else { rect(&h, &lane).center().y };
        click(&mut h, pos2(at.x, y));
        let m = h.state().view.cursor_moment().expect("a cursor");
        let (num, den) = m.fraction();
        assert_eq!(1_000 % den, 0, "on a picosecond: {num}/{den}");
        let off = m.lossy_since(Moment::new(Tick(ps.at), 1, 5).expect("a fifth"));
        assert!(off.abs() < 0.002, "under the pointer: {off} ns off, folded: {is_folded}");
    }
}

/// The signals of two runs in one lane of an app, each on its run's clock.
#[test]
fn an_apps_lane_takes_signals_of_runs_with_a_clock_each() {
    let sample = SampleStore::new(9).expect("sample store");
    let (ps, fs) = (Fine { parts: 1_000, at: 4_321 }, Fine { parts: 1_000_000, at: 4_321 });
    let (ps_run, track) = ps.write(&sample, 0xF1);
    let (fs_run, same) = fs.write(&sample, 0xF2);
    assert_eq!(track, same, "one bank in both runs");
    // the run before shows over a part of the newer one: both are looked at
    let span = ClockSpan {
        clock: HOST,
        span: TickSpan::new(Tick(0), Tick(1_000)).expect("in order"),
    };
    sample.store.put(ps_run, &[track], Some(span), Aborted::Refuse).expect("shown");
    let of = |run| SignalSource::Bank { track, run: Some(run), signal: 0 };
    let mut h = shown(sample, ps.at, 3.0);
    let lane = SignalLane::new("both")
        .with("ps", of(ps_run), ValueStyle::default())
        .with("fs", of(fs_run), ValueStyle::default());
    let t = h.state_mut().timeline.as_mut().expect("shown once");
    t.set_view("app.both", Some(Box::new(lane)));
    settle(&mut h, 8);
    h.state_mut().view.set_cursor_moment(Some(ps.place(350)));
    settle(&mut h, 2);
    for row in 0..2 {
        let highs = begins(&mut h, "app.both", (row, Look::High, 3.0));
        assert!(are_near(&highs, &[1.2, 1.8]), "{highs:?} in row {row}");
        assert_eq!(with_lane(&mut h, "app.both", |l| l.at_cursor(row).to_owned()), "1", "row {row}");
    }
}

/// A run whose clock was mapped anew: each segment draws what it holds, and nothing stands between them.
#[test]
fn a_run_with_two_segments_draws_what_each_holds() {
    let sample = SampleStore::new(9).expect("sample store");
    let key = 0xF1;
    let map = map(key, vec![segment(0, Some(5_000), 100, 1_000), segment(15_000, None, 115, 1_000)]);
    let edges: &[i64] = &[2_500, 9_000, 17_250];
    let (_, track) = write_mapped(&sample.store, (&clock(key, 1_000), &map), &[edges], Tick(40_000)).expect("the bank's run");
    let mut h = shown(sample, 101, 30.0);
    let lane = id(track, 0);
    let near = |got: Vec<f64>, exact: &[f64]| {
        let same = got.len() == exact.len() && got.iter().zip(exact).all(|(a, b)| (a - b).abs() < 0.1);
        assert!(same, "{got:?}, not {exact:?}");
    };
    near(begins(&mut h, &lane, (0, Look::High, 30.0)), &[2.5, 17.25]);
    near(begins(&mut h, &lane, (0, Look::Low, 30.0)), &[0.0, 15.0]);
    let hole = Look::Gap(Some(eventfull_signal::GapCause::NotMapped));
    near(begins(&mut h, &lane, (0, hole, 30.0)), &[5.0]);
    let r = rect(&h, &lane);
    h.hover_at(pos2(r.left() + r.width() / 3.0, r.center().y));
    card_up(&mut h);
    assert!(h.query_by_label_contains("its clock has no time here").is_some(), "the card says why");
}

/// The bank is drawn up to the last tick of its clock, 2 h 33 min 43 s at 1 fs; a window behind it is empty.
#[test]
fn past_the_last_tick_of_its_clock_a_lane_is_empty() {
    let sample = SampleStore::new(9).expect("sample store");
    let (key, parts) = (0xF1, 1_000_000);
    let map = map(key, vec![segment(0, None, 0, parts)]);
    let (_, track) = write_mapped(&sample.store, (&clock(key, parts), &map), &[&[5]], Tick(i64::MAX)).expect("the bank's run");
    let last = i64::MAX / i64::from(parts);
    let mut h = shown(sample, last, 3.0);
    let lane = id(track, 0);
    let width = f64::from(rect(&h, &lane).width());
    let end = with_lane(&mut h, &lane, |l| l.pieces().iter().map(|p| p.along1).fold(0.0, f64::max)) / width * 3.0;
    let exact = 1.0 + (i64::MAX % i64::from(parts)) as f64 / f64::from(parts);
    assert!((end - exact).abs() < 0.01, "drawn to {end} ns, the clock ends at {exact}");
    h.state_mut().view = view(&h.state().view, (last + 1_000, 0.0, 3e-9));
    settle(&mut h, 8);
    let (pieces, is_failed) = with_lane(&mut h, &lane, |l| (l.pieces().len(), l.is_failed()));
    assert_eq!((pieces, is_failed), (0, false), "empty, without a refusal");
}
