//! Play slower than real time (TL-397): the ladder of speeds and its keys, their texts, and where the playhead stands.

use std::sync::Arc;

use eventfull_time::{AxisAnchor, ClockKey, FloatSecs, Moment, Ratio64, Rounding, Tick, TickSpan};
use eventfull_view::{
    EdgesOf, ManualPlayClock, MomentSpan, PlayClock, PlaySource, Selection, SlowPlay, Spans, Speed, SpeedError, ViewContext, ViewState,
};

use crate::{ns, span, view};

fn ratio(num: u64, den: u64) -> Ratio64 {
    Ratio64::new(num, den).expect("a ratio")
}

/// `1 / times` of real time, backward where `reverse`.
fn part(times: u64, reverse: bool) -> Speed {
    Speed::of(ratio(1, times), reverse).expect("a speed")
}

fn at(t: i64, num: u128, den: u128) -> Moment {
    Moment::new(Tick(t), num, den).expect("a fraction")
}

/// A view playing on its own clock.
struct Plays {
    view: ViewState,
    time: ManualPlayClock,
    clock: Arc<dyn PlayClock>,
    run: Option<TickSpan>,
}

impl Plays {
    /// From `from` at `speed`, its first frame drawn.
    fn new(from: Moment, speed: Speed, run: Option<TickSpan>) -> Self {
        let time = ManualPlayClock::new();
        let mut view = view(0.0, 10.0);
        view.set_cursor_moment(Some(from));
        view.transport_mut().play(speed);
        let mut plays = Self { view, clock: Arc::new(time.clone()), time, run };
        plays.frame();
        plays
    }

    fn frame(&mut self) -> Moment {
        self.view.advance(&self.clock, self.run).expect("advance");
        self.view.cursor_moment().expect("a playhead")
    }

    /// `seconds` go by, then a frame: where the playhead stands.
    fn after(&mut self, seconds: f64) -> Moment {
        self.time.step(FloatSecs::of(seconds));
        self.frame()
    }
}

#[test]
fn the_slower_key_goes_down_the_ladder_and_l_up_again() {
    let mut v = view(0.0, 10.0);
    let t = v.transport_mut();
    t.play(Speed::new(3).expect("a speed"));
    let mut down = vec![t.playing().expect("plays")];
    while t.slower() {
        down.push(t.playing().expect("plays"));
    }
    let texts: Vec<String> = down.iter().take(10).map(Speed::to_string).collect();
    assert_eq!(texts, ["3×", "2×", "1×", "1/2×", "1/5×", "1/10×", "1/20×", "1/50×", "1/100×", "5 ms/s"]);
    assert_eq!(down.last(), Some(&Speed::SLOWEST));
    assert_eq!(down.len(), 3 + 27, "three rungs in each of nine decades");
    assert_eq!((t.next_slower(), t.playing()), (None, Some(Speed::SLOWEST)), "it stays at the slowest");
    for want in down.iter().rev().skip(1) {
        t.forward();
        assert_eq!(t.playing().as_ref(), Some(want), "L goes back up");
    }
}

#[test]
fn below_real_time_j_and_l_turn_at_the_same_speed() {
    let mut v = view(0.0, 10.0);
    let t = v.transport_mut();
    assert!(t.slower(), "paused, it plays");
    assert_eq!(t.playing(), Some(part(2, false)));
    t.slower();
    t.reverse();
    assert_eq!(t.playing(), Some(part(5, true)), "J turns round");
    t.slower();
    assert_eq!(t.playing(), Some(part(10, true)), "slower the same way");
    t.reverse();
    t.reverse();
    t.reverse();
    assert_eq!(t.playing(), Some(Speed::REVERSE), "J faster backward, up to real time");
    t.slower();
    t.forward();
    assert_eq!(t.playing(), Some(part(2, false)), "L turns round");
}

#[test]
fn a_speed_is_a_ratio_within_its_limits_and_steps_to_the_next_rung() {
    assert_eq!(Speed::of(ratio(1, 1_000_000_001), false), Err(SpeedError::TooSlow));
    assert_eq!(Speed::of(ratio(255, 2), false), Err(SpeedError::TooFast));
    assert_eq!(Speed::of(ratio(4, 2), true).map(Speed::whole), Ok(Some(-2)));
    let between = Speed::of(ratio(3, 2), false).expect("a speed");
    assert_eq!((between.whole(), between.to_string()), (None, "3/2×".to_owned()));
    assert_eq!(between.slower(), Some(Speed::FORWARD));
    assert_eq!(part(3, false).slower(), Some(part(5, false)));
    let mut v = view(0.0, 10.0);
    let t = v.transport_mut();
    t.play(part(3, false));
    t.forward();
    assert_eq!(t.playing(), Some(part(2, false)));
    t.play(between);
    t.forward();
    assert_eq!(t.playing(), Speed::new(2));
}

#[test]
fn a_speed_says_times_near_real_time_and_data_per_second_far_below() {
    for (speed, text) in [
        (Speed::REVERSE, "\u{2212}1×"),
        (part(2, true), "\u{2212}1/2×"),
        (part(1_000, false), "1 ms/s"),
        (part(50_000, false), "20 µs/s"),
        (part(1_000_000, true), "\u{2212}1 µs/s"),
        (Speed::SLOWEST, "1 ns/s"),
    ] {
        assert_eq!(speed.to_string(), text);
    }
}

#[test]
fn the_slowest_play_moves_by_the_exact_amount_over_an_hour() {
    for (speed, sign) in [(Speed::SLOWEST, 1), (Speed::SLOWEST.turned(), -1)] {
        let mut p = Plays::new(at(5_000, 1, 3), speed, None);
        let mut before = p.view.cursor_moment().expect("a playhead");
        for _ in 0..14_400 {
            let now = p.after(0.25);
            let went_on = if sign > 0 { now > before } else { now < before };
            assert!(went_on, "never back, never at rest: {before:?} to {now:?}");
            before = now;
        }
        assert_eq!(before, at(5_000 + sign * 3_600, 1, 3), "3600 ns in 3600 s");
    }
    let mut p = Plays::new(at(0, 0, 1), Speed::SLOWEST, None);
    assert_eq!(p.after(0.25), at(0, 1, 4), "between two ticks");
}

/// The rule for whole speeds from before the ratio: the nearest tick to the seconds times the speed.
#[test]
fn whole_speeds_move_as_before() {
    for times in [1_i8, 2, 3, 8, 127, -1, -2, -7] {
        let start = Tick(3_600_000_000_007);
        let mut p = Plays::new(start.into(), Speed::new(times).expect("a speed"), None);
        let anchor = AxisAnchor::new(ClockKey(1), start);
        for k in 1..200 {
            let now = p.after(0.016_683_35);
            let gone = FloatSecs::of(p.clock.now().get() * f64::from(times));
            let old = anchor.tick_at(&ns(), gone, Rounding::NearestEven).expect("a tick");
            assert_eq!(now, Moment::at(old), "{times} times, frame {k}");
        }
    }
}

#[test]
fn a_slow_play_loops_between_ticks_and_stops_at_the_end() {
    let (start, end) = (at(10, 1, 4), at(11, 3, 4));
    for (reverse, want) in [(false, at(10, 3, 4)), (true, at(11, 1, 4))] {
        let mut p = Plays::new(start, part(1_000_000_000, reverse), None);
        p.view.select(Selection::range_only_moments(MomentSpan::between(start, end)));
        assert!(p.view.play_loop());
        p.frame();
        assert_eq!(p.after(5.0), want, "three rounds of 1.5 ns and half a tick more");
        assert!(p.view.transport().is_looping());
    }
    for (reverse, stop) in [(false, 12), (true, 8)] {
        let mut p = Plays::new(at(10, 1, 2), part(1_000_000_000, reverse), Some(span(8, 12)));
        let near = p.after(1.25);
        assert!(near != Moment::at(Tick(stop)) && p.view.transport().playing().is_some(), "not there yet: {near:?}");
        p.after(60.0);
        assert_eq!(p.view.cursor_moment(), Some(Moment::at(Tick(stop))), "at the end itself");
        assert_eq!(p.view.transport().playing(), None);
        assert!(p.view.stop().expect("stops"));
        assert_eq!(p.view.cursor_moment(), Some(at(10, 1, 2)), "Stop goes back to the exact start");
    }
}

#[test]
fn a_slow_play_backward_stops_at_the_start_of_its_stretch() {
    let mut p = Plays::new(at(20, 3, 10), part(1_000_000_000, true), None);
    p.view.pause();
    p.view.set_stretches(&Arc::new([span(5, 9), span(20, 30)].into_iter().collect::<Spans>()));
    p.view.transport_mut().play(part(1_000_000_000, true));
    assert!(p.view.play_stretch().expect("plays"));
    p.frame();
    p.after(2.0);
    assert_eq!(p.view.cursor_moment(), Some(Moment::at(Tick(20))), "the start was still ahead");
    assert_eq!(p.view.transport().playing(), None);
}

#[test]
fn a_jump_back_leaves_an_edge_just_passed_behind_in_slow_play() {
    let mut p = Plays::new(at(20, 0, 1), Speed::SLOWEST, None);
    p.view.set_stretches(&Arc::new([span(5, 9), span(20, 30)].into_iter().collect::<Spans>()));
    p.after(0.25);
    assert_eq!(p.view.stretch_edge(false, EdgesOf::Together, None), Some(Tick(9)), "passed a quarter second ago");
    p.after(2.0);
    assert_eq!(p.view.stretch_edge(false, EdgesOf::Together, None), Some(Tick(20)));
}

#[test]
fn a_linked_view_goes_on_slowly_by_the_same_formula() {
    let ctx = ViewContext::new(ClockKey(1));
    let mut p = Plays::new(at(7, 0, 1), Speed::SLOWEST, None);
    p.view.link(&ctx).expect("same clock");
    let mut other = view(0.0, 10.0);
    other.link(&ctx).expect("same clock");
    p.frame();
    for k in 1..40_u32 {
        p.time.step(FloatSecs::of(0.125));
        other.sync();
        let shown = other.cursor_moment();
        assert_eq!(shown, Some(at(7 + i64::from(k / 8), u128::from(k % 8), 8)), "without a frame of the one that plays");
        if k % 5 == 0 {
            assert_eq!(Some(p.frame()), shown, "one formula");
        }
    }
}

#[test]
fn a_hosts_player_is_asked_for_slow_play_only_once_it_says_it_can() {
    let mut v = view(0.0, 10.0);
    let t = v.transport_mut();
    assert_eq!(t.slow_play(), SlowPlay::Plays, "the view's own clock plays at any speed");
    t.play(Speed::SLOWEST);
    t.set_source(PlaySource::Host);
    assert_eq!((t.slow_play(), t.playing()), (SlowPlay::Refused, None), "paused, not played at another speed");
    t.play(Speed::SLOWEST);
    assert_eq!(t.playing(), None, "refused");
    t.play(Speed::FORWARD);
    assert!(!t.slower());
    assert_eq!(t.playing(), Some(Speed::FORWARD));
    t.set_slow_play(SlowPlay::Silent);
    assert!(t.slower());
    assert_eq!(t.playing(), Some(part(2, false)));
}
