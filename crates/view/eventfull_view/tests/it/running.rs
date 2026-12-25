//! A play shared with linked views (IX-15, API-1): between two frames of the view that plays, a linked view works out the
//! playhead by the same formula, and never past where play stops.

use std::sync::Arc;

use eventfull_time::{Clock, ClockKey, ClockMap, ClockOrigin, FloatSecs, MapSegment, Rate, Ratio64, Tick, TickSpan};
use eventfull_view::{ManualPlayClock, PlayClock, PlaySource, Playhead, Selection, Speed, ViewContext, ViewState};
use exact_units::Magnitude;

use crate::{span, view};

const S: i64 = 1_000_000_000;

/// A view linked to a context, playing at `speed` from 2 s on, its clock at 0; `run` is the run's extent.
struct Plays {
    ctx: ViewContext,
    view: ViewState,
    time: ManualPlayClock,
    clock: Arc<dyn PlayClock>,
    run: Option<TickSpan>,
}

impl Plays {
    fn new(speed: i8, run: Option<TickSpan>) -> Self {
        let ctx = ViewContext::new(ClockKey(1));
        let mut view = view(0.0, 10.0);
        view.link(&ctx).expect("same clock");
        view.set_cursor(Some(Tick(2 * S)));
        view.transport_mut().play(Speed::new(speed).expect("a speed"));
        let time = ManualPlayClock::new();
        let mut plays = Self { ctx, view, clock: Arc::new(time.clone()), time, run };
        plays.frame();
        plays
    }

    /// A frame of the view that plays.
    fn frame(&mut self) {
        self.view.advance(&self.clock, self.run).expect("advance");
    }

    /// `seconds` go by without a frame of the view that plays.
    fn wait(&self, seconds: f64) {
        self.time.step(FloatSecs::of(seconds));
    }

    /// What a linked view shows now: the tick, and whether it moves.
    fn shown(&self) -> (Option<Tick>, bool) {
        let Playhead { at, moves } = self.ctx.get().1.playhead();
        (at, moves)
    }

    /// Checks that the view that plays stands where a linked view shows it.
    fn agrees(&mut self) {
        let (at, _) = self.shown();
        self.frame();
        assert_eq!(self.view.cursor(), at, "one formula");
    }
}

#[test]
fn a_linked_view_goes_on_without_a_frame_of_the_one_that_plays() {
    let mut p = Plays::new(2, None);
    assert_eq!(p.shown(), (Some(Tick(2 * S)), true));
    p.wait(0.25);
    assert_eq!(p.shown(), (Some(Tick(2 * S + S / 2)), true), "at twice real time");
    assert_eq!(p.view.cursor(), Some(Tick(2 * S)), "the one that plays drew nothing");
    p.agrees();
    p.wait(0.5);
    assert_eq!(p.shown(), (Some(Tick(3 * S + S / 2)), true), "and on after its frame");
}

#[test]
fn a_linked_view_stops_where_play_stops() {
    for (speed, end) in [(1, 5 * S), (-1, S)] {
        let mut p = Plays::new(speed, Some(span(S, 5 * S)));
        p.wait(60.0);
        assert_eq!(p.shown(), (Some(Tick(end)), false), "at the end of the run, at rest");
        assert!(p.view.transport().playing().is_some(), "only the view that plays ends play");
        p.agrees();
        assert_eq!(p.view.transport().playing(), None);
        assert_eq!(p.shown(), (Some(Tick(end)), false), "and stays there");
    }
}

#[test]
fn a_linked_view_wraps_with_a_loop() {
    for (speed, at) in [(1, 2 * S + S / 4), (-1, 3 * S - S / 4)] {
        let mut p = Plays::new(speed, None);
        p.view.select(Selection::range_only(span(2 * S, 3 * S)));
        assert!(p.view.play_loop());
        p.frame();
        p.wait(3.25);
        assert_eq!(p.shown(), (Some(Tick(at)), true), "in the fourth round");
        p.agrees();
    }
}

#[test]
fn a_pause_a_stop_and_a_jump_show_at_once() {
    let mut p = Plays::new(1, None);
    p.wait(0.5);
    p.frame();
    p.view.pause();
    p.wait(0.5);
    assert_eq!(p.shown(), (Some(Tick(2 * S + S / 2)), false), "paused where it stood");

    p.view.transport_mut().play(Speed::FORWARD);
    p.frame();
    p.view.rewind(Tick(7 * S)).expect("rewinds");
    p.wait(0.5);
    assert_eq!(p.shown(), (Some(Tick(7 * S)), false), "at the jump's end until play goes on from there");
    p.frame();
    p.wait(0.5);
    assert_eq!(p.shown(), (Some(Tick(7 * S + S / 2)), true));

    p.view.stop().expect("stops");
    p.wait(0.5);
    assert_eq!(p.shown(), (p.view.stop_to(), false), "back where play began");
}

/// A cursor another view or the host puts ends the word of the play before it.
#[test]
fn a_cursor_put_by_another_view_holds_until_play_goes_on_from_it() {
    let mut p = Plays::new(1, None);
    p.wait(0.5);
    p.ctx.update(|s| s.cursor = Some(Tick(6 * S))).expect("same clock");
    p.wait(0.5);
    assert_eq!(p.shown(), (Some(Tick(6 * S)), false));
    assert!(p.view.sync());
    p.frame();
    p.wait(0.5);
    assert_eq!(p.shown(), (Some(Tick(6 * S + S / 2)), true), "play goes on from there");
}

#[test]
fn a_view_that_goes_away_takes_its_play_with_it() {
    let p = Plays::new(1, None);
    let ctx = p.ctx.clone();
    drop(p.view);
    p.time.step(FloatSecs::of(1.0));
    assert_eq!(ctx.get().1.playhead(), Playhead { at: Some(Tick(2 * S)), moves: false });
}

/// A host that takes the playhead over, and does not move it yet, holds it for all.
#[test]
fn a_playhead_a_host_holds_stands_still_for_all() {
    let mut p = Plays::new(1, None);
    p.wait(0.5);
    p.frame();
    p.view.transport_mut().set_source(PlaySource::Host);
    p.frame();
    p.wait(0.5);
    assert_eq!(p.shown(), (Some(Tick(2 * S + S / 2)), false), "held");

    p.view.drive_by(&p.clock, Tick(3 * S), Some(span(S, 4 * S))).expect("drives");
    p.frame();
    p.wait(0.5);
    assert_eq!(p.shown(), (Some(Tick(3 * S + S / 2)), true), "the host's player goes on by the clock");
    p.wait(60.0);
    assert_eq!(p.shown(), (Some(Tick(4 * S)), false), "to where it ends");
}

/// Another timeline of the same time shows the playhead the same way, and goes back with a pause to where play stood.
#[test]
fn a_second_view_state_watches_the_play() {
    let mut p = Plays::new(1, None);
    let mut other = view(0.0, 10.0);
    other.link(&p.ctx).expect("same clock");
    assert!(other.watches_play());
    let version = p.ctx.version();
    p.wait(0.5);
    assert!(other.sync(), "it moved");
    assert_eq!(other.cursor(), Some(Tick(2 * S + S / 2)));
    assert_eq!(p.ctx.version(), version, "a view that watches changes nothing");
    p.view.pause();
    assert!(other.sync());
    assert_eq!(
        (other.cursor(), other.watches_play()),
        (Some(Tick(2 * S)), false),
        "where the one that plays paused"
    );
}

/// Through a clock map the play counts on the clock of the view that plays and shows on the context's.
#[test]
fn a_play_crosses_a_clock_map() {
    let other = ClockKey(2);
    let clock = Clock::with_tick_resolution(other, ClockOrigin::Free, Rate::new(Magnitude::pow10(9)), "context".to_owned()).expect("valid");
    // half as many ticks, 5 s on, up to 4 s of the view's clock
    let half = MapSegment::new(Tick(0), Some(Tick(4 * S)), Tick(5 * S), Ratio64::new(1, 2).expect("positive"), 0).expect("not empty");
    let map = ClockMap::new(ClockKey(1), other, vec![half]).expect("one segment");
    let ctx = ViewContext::new(other);
    let mut p = Plays::new(1, None);
    p.view.link_through(&ctx, &clock, map).expect("links");
    p.ctx = ctx;
    p.view.set_cursor(Some(Tick(2 * S)));
    p.frame();
    p.wait(1.0);
    assert_eq!(p.shown(), (Some(Tick(6 * S + S / 2)), true), "3 s of the view's clock");
    p.wait(2.0);
    assert_eq!(p.shown(), (None, true), "off the map: no cursor");
}
