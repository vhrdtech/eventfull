//! The replay transport (IX-15, IX-22) and the host's playhead (IX-21): the speed steps, the own clock, stops, follow, detach,
//! loop play of the selection (TL-212), Stop back to where play began (TL-237).

use std::sync::Arc;

use eventfull_time::{FloatSecs, Tick};
use eventfull_view::{
    COMMANDS, Command, CommandHistory, EdgesOf, Follow, LaneEdges, LayoutOwned, ManualPlayClock, PlayClock, PlaySource, SPEED_LIMIT,
    SPEED_TOP_DEFAULT, Selection, Spans, Speed, TopSpeedError, ViewContext, Viewport, apply,
};

use crate::{close, span, view};

const S: i64 = 1_000_000_000;

/// `clock` as the transport takes it.
fn on(clock: &ManualPlayClock) -> Arc<dyn PlayClock> {
    Arc::new(clock.clone())
}

fn speed(v: &eventfull_view::ViewState) -> Option<i8> {
    v.transport().playing().and_then(Speed::whole)
}

#[test]
fn l_and_j_step_one_times_each_way_and_k_pauses() {
    let mut v = view(0.0, 10.0);
    let t = v.transport_mut();
    t.forward();
    assert_eq!(t.playing(), Some(Speed::FORWARD), "L from paused plays in real time");
    for want in [2, 3, 4, 5, 6, 7, 8, 8] {
        t.forward();
        assert_eq!(t.playing().and_then(Speed::whole), Some(want), "L steps one times up to the top, 8, and stays");
    }
    for want in [7, 6, 5, 4, 3, 2, 1, -1, -2, -3] {
        t.reverse();
        assert_eq!(t.playing().and_then(Speed::whole), Some(want), "J steps one times down, past 0 to backward");
    }
    t.forward();
    assert_eq!(t.playing().and_then(Speed::whole), Some(-2), "L while backward slows it one times");
    t.pause();
    assert_eq!(t.playing(), None);
    t.forward();
    assert_eq!(t.playing(), Some(Speed::FORWARD), "after K, L plays in real time");
    t.pause();
    t.reverse();
    assert_eq!(t.playing(), Some(Speed::REVERSE), "after K, J plays back in real time");
    t.pause();
    t.play_pause();
    assert_eq!(t.playing(), Some(Speed::FORWARD), "it plays forward");
    t.play_pause();
    assert_eq!(t.playing(), None, "it pauses");
}

#[test]
fn a_speed_is_any_times_but_0_up_to_the_limit() {
    assert_eq!(Speed::new(3).and_then(Speed::whole), Some(3));
    assert_eq!(Speed::new(-100).and_then(Speed::whole), Some(-100));
    assert!(Speed::new(0).is_none(), "no speed 0");
    assert!(Speed::new(i8::MIN).is_none(), "none past the limit");
}

#[test]
fn the_top_speed_bounds_the_steps_and_slows_faster_play() {
    let mut v = view(0.0, 10.0);
    let t = v.transport_mut();
    assert_eq!(t.top_speed(), SPEED_TOP_DEFAULT);
    t.set_top_speed(3).expect("a top in range");
    for _ in 0..5 {
        t.reverse();
    }
    assert_eq!(t.playing().and_then(Speed::whole), Some(-3), "J stops at the top backward too");
    t.set_top_speed(2).expect("a top in range");
    assert_eq!(t.playing().and_then(Speed::whole), Some(-2), "play past a lowered top goes on at it, the same way");
    assert_eq!(t.set_top_speed(0), Err(TopSpeedError(0)));
    assert_eq!(t.set_top_speed(SPEED_LIMIT + 1), Err(TopSpeedError(SPEED_LIMIT + 1)));
    assert_eq!(t.top_speed(), 2, "a refused top leaves the top");
    t.set_top_speed(SPEED_LIMIT).expect("the limit is a top");
}

#[test]
fn the_own_clock_moves_the_playhead_by_its_seconds_times_the_speed() {
    let mut v = view(0.0, 10.0);
    let clock = ManualPlayClock::new();
    v.set_cursor(Some(Tick(S)));
    assert!(!v.advance(&on(&clock), None).expect("advance"), "paused: nothing moves");
    v.transport_mut().forward();
    clock.step(FloatSecs::of(5.0));
    assert!(
        !v.advance(&on(&clock), None).expect("advance"),
        "the first advance takes its origin: time before play does not count"
    );
    clock.step(FloatSecs::of(0.5));
    assert!(v.advance(&on(&clock), None).expect("advance"));
    assert_eq!(v.cursor(), Some(Tick(S + S / 2)));
    v.transport_mut().forward();
    v.advance(&on(&clock), None).expect("advance");
    clock.step(FloatSecs::of(0.25));
    v.advance(&on(&clock), None).expect("advance");
    assert_eq!(v.cursor(), Some(Tick(2 * S)), "twice real time from where the speed changed");
    v.transport_mut().reverse();
    v.transport_mut().reverse();
    v.advance(&on(&clock), None).expect("advance");
    clock.step(FloatSecs::of(1.0));
    v.advance(&on(&clock), None).expect("advance");
    assert_eq!(v.cursor(), Some(Tick(S)), "back in real time");
}

#[test]
fn a_seek_while_playing_goes_on_from_there() {
    let mut v = view(0.0, 10.0);
    let clock = ManualPlayClock::new();
    v.set_cursor(Some(Tick(0)));
    v.transport_mut().play(Speed::FORWARD);
    v.advance(&on(&clock), None).expect("advance");
    clock.step(FloatSecs::of(1.0));
    v.advance(&on(&clock), None).expect("advance");
    v.set_cursor(Some(Tick(5 * S)));
    v.advance(&on(&clock), None).expect("advance");
    clock.step(FloatSecs::of(1.0));
    v.advance(&on(&clock), None).expect("advance");
    assert_eq!(v.cursor(), Some(Tick(6 * S)), "a click plays on from the click");
    v.drive(Tick(2 * S)).expect("drive");
    v.advance(&on(&clock), None).expect("advance");
    clock.step(FloatSecs::of(0.5));
    v.advance(&on(&clock), None).expect("advance");
    assert_eq!(v.cursor(), Some(Tick(2 * S + S / 2)), "a drive on the own clock is a seek");
}

#[test]
fn play_stops_at_the_runs_end_and_starts_again_from_its_start() {
    let mut v = view(0.0, 10.0);
    let clock = ManualPlayClock::new();
    let run = span(0, 2 * S);
    v.set_cursor(Some(Tick(S)));
    v.transport_mut().play(Speed::new(2).expect("a speed"));
    v.advance(&on(&clock), Some(run)).expect("advance");
    clock.step(FloatSecs::of(1.0));
    v.advance(&on(&clock), Some(run)).expect("advance");
    assert_eq!(v.cursor(), Some(Tick(2 * S)), "held at the end");
    assert_eq!(speed(&v), None, "and paused");
    v.transport_mut().play_pause();
    v.advance(&on(&clock), Some(run)).expect("advance");
    assert_eq!(v.cursor(), Some(Tick(0)), "a play from the end starts at the start");
    v.transport_mut().reverse();
    v.advance(&on(&clock), Some(run)).expect("advance");
    assert_eq!(v.cursor(), Some(Tick(2 * S)), "a play back from the start starts at the end");
    clock.step(FloatSecs::of(0.5));
    v.advance(&on(&clock), Some(run)).expect("advance");
    assert_eq!(v.cursor(), Some(Tick(2 * S - S / 2)));
    clock.step(FloatSecs::of(2.0));
    v.advance(&on(&clock), Some(run)).expect("advance");
    assert_eq!((v.cursor(), speed(&v)), (Some(Tick(0)), None), "a play back stops at the start");
}

#[test]
fn without_a_cursor_play_starts_at_the_windows_edge() {
    let mut v = view(3.0, 2.0);
    let clock = ManualPlayClock::new();
    v.transport_mut().forward();
    assert!(v.advance(&on(&clock), None).expect("advance"));
    assert_eq!(v.cursor(), Some(Tick(3 * S)));
    let mut v = view(3.0, 2.0);
    v.transport_mut().reverse();
    v.advance(&on(&clock), None).expect("advance");
    assert_eq!(v.cursor(), Some(Tick(5 * S)));
}

/// TL-310: a rewind puts the playhead at the start and shows it, also from a window far off; paused, follow lets go.
#[test]
fn a_rewind_brings_the_start_into_view() {
    let mut v = view(20.0, 24.0);
    v.set_cursor(Some(Tick(22 * S)));
    v.rewind(Tick(S)).expect("rewind");
    assert_eq!(v.cursor(), Some(Tick(S)));
    assert!(v.visible().expect("a window").contains(Tick(S)), "{:?}", v.window());
    assert!(v.transport().is_detached(), "live data does not take the window off the start");
    let before = v.window();
    v.rewind(Tick(S)).expect("rewind");
    assert_eq!(v.window(), before, "a start in view leaves the window");
}

/// TL-310: playing, a rewind goes on playing from the start and keeps follow.
#[test]
fn a_rewind_while_playing_keeps_follow() {
    let mut v = view(20.0, 24.0);
    v.transport_mut().forward();
    v.rewind(Tick(S)).expect("rewind");
    assert_eq!(speed(&v), Some(1));
    assert_eq!(v.cursor(), Some(Tick(S)));
    assert!(!v.transport().is_detached());
}

#[test]
fn follow_turns_pages_or_holds_the_playhead_at_its_place() {
    let mut v = view(0.0, 2.0);
    let clock = ManualPlayClock::new();
    assert_eq!(v.transport().follow(), Follow::Place, "follow holds the playhead at its place by default");
    v.transport_mut().set_follow(Follow::Page);
    v.set_cursor(Some(Tick(1_900_000_000)));
    v.transport_mut().forward();
    v.advance(&on(&clock), None).expect("advance");
    assert!(close(v.window().start().get(), 0.0), "in view: the page stays");
    clock.step(FloatSecs::of(0.2));
    v.advance(&on(&clock), None).expect("advance");
    let lead = eventfull_view::FOLLOW_PAGE_LEAD * 2.0;
    assert!(
        close(v.window().start().get(), 2.1 - lead),
        "a page turn puts the playhead near the start edge: {:?}",
        v.window()
    );
    assert!(close(v.window().span().get(), 2.0), "the zoom stays");
    v.transport_mut().reverse();
    v.advance(&on(&clock), None).expect("advance");
    clock.step(FloatSecs::of(0.3));
    v.advance(&on(&clock), None).expect("advance");
    assert!(close(v.window().end().get(), 1.8 + lead), "playing back, near the end edge: {:?}", v.window());
    v.transport_mut().set_follow(Follow::Place);
    clock.step(FloatSecs::of(0.1));
    v.advance(&on(&clock), None).expect("advance");
    assert!(close(v.window().center().get(), 1.7), "at the default place, the middle: {:?}", v.window());
    v.transport_mut().set_follow_place(0.25).expect("a finite place");
    clock.step(FloatSecs::of(0.1));
    v.advance(&on(&clock), None).expect("advance");
    assert!(close(v.window().start().get(), 1.6 - 0.5), "a quarter in from the start edge: {:?}", v.window());
}

#[test]
fn the_follow_place_stops_at_the_edges_and_refuses_nan() {
    let mut v = view(0.0, 2.0);
    v.transport_mut().set_follow_place(1.7).expect("a finite place");
    assert_eq!(v.transport().follow_place(), 1.0);
    v.transport_mut().set_follow_place(-3.0).expect("a finite place");
    assert_eq!(v.transport().follow_place(), 0.0);
    assert_eq!(v.transport_mut().set_follow_place(f64::NAN), Err(eventfull_view::WindowError::NotFinite));
    assert_eq!(v.transport().follow_place(), 0.0, "a refused place leaves it");
}

#[test]
fn a_hosts_follow_time_moves_the_window_playing_or_not_until_a_pan_lets_go() {
    let mut v = view(0.0, 2.0);
    let vp = Viewport::new(1000.0).expect("viewport");
    v.transport_mut().set_follow_place(0.9).expect("a finite place");
    v.follow_to(Tick(10 * S)).expect("follow");
    assert!(close(v.window().start().get(), 10.0 - 1.8), "paused, the newest tick at 90 %: {:?}", v.window());
    assert_eq!(v.cursor(), None, "the cursor stays");
    v.pan_px(-100.0, vp).expect("pan");
    assert!(v.transport().is_detached(), "a pan lets go, paused too");
    let w = v.window();
    v.follow_to(Tick(11 * S)).expect("follow");
    assert_eq!(v.window(), w, "let go: the window stays where the person put it");
    v.set_following(true).expect("follow on");
    v.follow_to(Tick(11 * S)).expect("follow");
    assert!(close(v.window().start().get(), 11.0 - 1.8), "taken back: {:?}", v.window());
    v.zoom_about_px(100.0, 2.0, vp).expect("zoom");
    assert!(!v.transport().is_detached(), "a zoom keeps follow");
    assert!(close(v.window().span().get(), 1.0), "zoomed in: {:?}", v.window());
    assert!(close(v.window().start().get(), 11.0 - 0.9), "about the handle, not the pointer: {:?}", v.window());
    v.zoom(0.5).expect("zoom");
    assert!(close(v.window().start().get(), 11.0 - 1.8), "out about the handle too: {:?}", v.window());
    v.set_span(FloatSecs::of(1.0)).expect("a standard width");
    assert!(close(v.window().start().get(), 11.0 - 0.9), "a width about the handle: {:?}", v.window());
    v.set_following(false).expect("follow off");
    v.zoom(2.0).expect("zoom");
    assert!(!v.transport().is_detached(), "follow off: nothing to let go");
    v.follow_to(Tick(20 * S)).expect("follow");
    assert!(v.window().end().get() < 20.0, "follow off");
}

#[test]
fn a_pan_leaves_follow_until_play_starts_again() {
    let mut v = view(0.0, 2.0);
    let clock = ManualPlayClock::new();
    let vp = Viewport::new(1000.0).expect("viewport");
    v.set_cursor(Some(Tick(0)));
    v.transport_mut().forward();
    v.advance(&on(&clock), None).expect("advance");
    v.pan_px(500.0, vp).expect("pan");
    assert!(v.transport().is_detached());
    let w = v.window();
    clock.step(FloatSecs::of(0.5));
    v.advance(&on(&clock), None).expect("advance");
    assert_eq!(v.window(), w, "detached: the window stays where the person put it");
    v.zoom(2.0).expect("zoom");
    assert!(v.transport().is_detached(), "a zoom keeps it let go");
    v.transport_mut().play(Speed::FORWARD);
    assert!(!v.transport().is_detached(), "play takes the view again");
    v.advance(&on(&clock), None).expect("advance");
    clock.step(FloatSecs::of(0.5));
    v.advance(&on(&clock), None).expect("advance");
    assert!(close(v.window().center().get(), 1.0), "following again: {:?}", v.window());
    v.transport_mut().pause();
    v.pan_px(100.0, vp).expect("pan");
    assert!(v.transport().is_detached(), "paused, a pan lets go too: the button shows it");
    v.transport_mut().play(Speed::FORWARD);
    assert!(!v.transport().is_detached(), "play takes the view again");
}

#[test]
fn the_host_drives_the_playhead_and_follow_keeps_it_in_view() {
    let mut v = view(0.0, 2.0);
    let clock = ManualPlayClock::new();
    v.transport_mut().set_follow(Follow::Page);
    v.transport_mut().set_source(PlaySource::Host);
    v.transport_mut().forward();
    v.drive(Tick(S)).expect("drive");
    clock.step(FloatSecs::of(1.0));
    assert!(!v.advance(&on(&clock), None).expect("advance"), "the host owns time");
    assert_eq!(v.cursor(), Some(Tick(S)));
    v.drive(Tick(3 * S)).expect("drive");
    assert!(
        close(v.window().start().get(), 3.0 - eventfull_view::FOLLOW_PAGE_LEAD * 2.0),
        "a page turn: {:?}",
        v.window()
    );
    v.transport_mut().pause();
    v.drive(Tick(9 * S)).expect("drive");
    assert_eq!(v.cursor(), Some(Tick(9 * S)), "paused, the host still seeks");
    assert!(v.window().end().get() < 9.0, "paused, follow leaves the window");
    v.transport_mut().play(Speed::FORWARD);
    v.set_following(false).expect("follow off");
    v.drive(Tick(20 * S)).expect("drive");
    assert!(v.window().end().get() < 20.0, "follow off");
}

#[test]
fn a_linked_view_sees_the_playhead() {
    let mut a = view(0.0, 2.0);
    let mut b = view(0.0, 2.0);
    let ctx = ViewContext::new(a.clock().key());
    a.link(&ctx).expect("link");
    b.link(&ctx).expect("link");
    let clock = ManualPlayClock::new();
    a.set_cursor(Some(Tick(0)));
    a.transport_mut().forward();
    a.advance(&on(&clock), None).expect("advance");
    clock.step(FloatSecs::of(0.5));
    a.advance(&on(&clock), None).expect("advance");
    assert!(b.sync());
    assert_eq!(b.cursor(), Some(Tick(S / 2)), "tables and gauges of other views animate");
    b.set_cursor(Some(Tick(S)));
    assert!(a.sync());
    clock.step(FloatSecs::of(0.5));
    a.advance(&on(&clock), None).expect("advance");
    clock.step(FloatSecs::of(0.5));
    a.advance(&on(&clock), None).expect("advance");
    assert_eq!(a.cursor(), Some(Tick(S + S / 2)), "a seek in another view plays on from there");
}

#[test]
fn transport_commands_run_on_the_view() {
    struct NoData;
    impl eventfull_view::CommandEnv for NoData {
        fn extent(&self) -> Option<eventfull_time::TickSpan> {
            None
        }
        fn span_of(&self, _: &eventfull_core::ItemRef) -> Option<eventfull_time::TickSpan> {
            None
        }
        fn step(
            &self,
            _: Tick,
            _: eventfull_view::Direction,
            _: Option<&eventfull_core::ItemRef>,
        ) -> Option<(eventfull_core::ItemRef, eventfull_time::TickSpan)> {
            None
        }
        fn step_error(
            &self,
            _: Tick,
            _: eventfull_view::Direction,
            _: Option<&eventfull_core::ItemRef>,
        ) -> Option<(eventfull_core::ItemRef, eventfull_time::TickSpan)> {
            None
        }
        fn tracks(&self) -> &[eventfull_view::lanes::TrackInfo] {
            &[]
        }
    }
    let mut v = view(0.0, 2.0);
    let mut layout = LayoutOwned::new("t");
    let mut history = CommandHistory::new();
    let mut run = |c: Command, v: &mut eventfull_view::ViewState| apply(&c, v, &mut layout, &mut history, &NoData).expect("runs");
    run(Command::PlayForward, &mut v);
    run(Command::PlayForward, &mut v);
    assert_eq!(speed(&v), Some(2));
    run(Command::PlayReverse, &mut v);
    assert_eq!(speed(&v), Some(1), "J: one times slower");
    run(Command::PlayReverse, &mut v);
    assert_eq!(speed(&v), Some(-1), "J from real time: backward");
    run(Command::PlaySlower, &mut v);
    assert_eq!(
        v.transport().playing().map(|s| s.to_string()).as_deref(),
        Some("\u{2212}1/2\u{d7}"),
        "slower the same way"
    );
    run(Command::Pause, &mut v);
    assert_eq!(speed(&v), None);
    run(Command::PlayPause, &mut v);
    assert_eq!(speed(&v), Some(1));
    run(Command::FollowPlayhead(false), &mut v);
    assert!(!v.transport().is_following());
    v.select(Selection::range_only(span(0, S)));
    run(Command::LoopSelection, &mut v);
    assert!(v.transport().is_looping(), "the loop command loops the selection");
    run(Command::LoopSelection, &mut v);
    assert_eq!((v.transport().is_looping(), speed(&v)), (false, None), "and again stops it");
    let key = |id| COMMANDS.iter().find(|c| c.id == id).and_then(|c| c.key);
    assert_eq!(
        [
            key("transport.reverse"),
            key("transport.slower"),
            key("transport.pause"),
            key("transport.forward"),
            key("transport.play_stretch"),
            key("transport.play_pause"),
            key("transport.loop")
        ],
        [
            Some("J"),
            Some("Shift+J"),
            Some("K"),
            Some("L"),
            Some("Space"),
            Some("Shift+Space"),
            Some("Ctrl+L")
        ]
    );
}

/// TL-141: while playing with the playhead crossing the page, the view keeps where play began: the cursor when play
/// started or the person last put it; none while paused. A speed change keeps it.
#[test]
fn the_view_keeps_where_play_began() {
    let mut v = view(0.0, 10.0);
    v.transport_mut().set_follow(Follow::Page);
    let clock = ManualPlayClock::new();
    v.set_cursor(Some(Tick(S)));
    assert_eq!(v.played_from(), None, "paused");
    v.transport_mut().forward();
    v.advance(&on(&clock), None).expect("advance");
    clock.step(FloatSecs::of(0.5));
    v.advance(&on(&clock), None).expect("advance");
    assert_eq!((v.cursor(), v.played_from()), (Some(Tick(S + S / 2)), Some(Tick(S))));
    v.transport_mut().forward();
    clock.step(FloatSecs::of(0.5));
    v.advance(&on(&clock), None).expect("advance");
    v.advance(&on(&clock), None).expect("advance");
    assert_eq!(v.played_from(), Some(Tick(S)), "a faster speed keeps it");
    v.set_cursor(Some(Tick(4 * S)));
    clock.step(FloatSecs::of(0.25));
    v.advance(&on(&clock), None).expect("advance");
    assert_eq!(v.played_from(), Some(Tick(4 * S)), "a seek while playing starts it again");
    v.transport_mut().pause();
    assert_eq!(v.played_from(), None, "paused");

    let mut v = view(0.0, 10.0);
    v.transport_mut().set_follow(Follow::Page);
    v.transport_mut().set_source(PlaySource::Host);
    v.set_cursor(Some(Tick(2 * S)));
    v.transport_mut().play(Speed::FORWARD);
    v.drive(Tick(2 * S + S / 30)).expect("drive");
    v.drive(Tick(2 * S + S / 15)).expect("drive");
    assert_eq!(v.played_from(), Some(Tick(2 * S)), "the host's playhead: from where the cursor stood");
}

/// TL-185: while follow holds the playhead at its place ([Follow::Place], the default) the page scrolls under it and
/// the offsets count from the playhead: no play start. Let go by a pan, or turning pages, the playhead crosses the
/// page and the view keeps where play began again.
#[test]
fn the_playhead_held_at_follows_place_is_no_play_start() {
    let mut v = view(0.0, 0.2);
    assert_eq!(v.transport().follow(), Follow::Place, "the default follow");
    v.transport_mut().set_source(PlaySource::Host);
    v.set_cursor(Some(Tick(S)));
    v.transport_mut().play(Speed::FORWARD);
    v.drive(Tick(S + S / 30)).expect("drive");
    v.drive(Tick(S + S / 15)).expect("drive");
    let w = v.window();
    assert!(close(w.center().get(), 1.0 + 1.0 / 15.0), "the playhead at the middle: {w:?}");
    assert_eq!(v.played_from(), None, "held at its place: offsets from the playhead");
    v.pan_px(-50.0, Viewport::new(1000.0).expect("a viewport")).expect("pan");
    v.drive(Tick(S + S / 10)).expect("drive");
    assert_eq!(v.played_from(), Some(Tick(S)), "let go: from where play began");

    let mut v = view(0.0, 0.2);
    v.transport_mut().set_source(PlaySource::Host);
    v.set_cursor(Some(Tick(S)));
    v.transport_mut().play(Speed::FORWARD);
    v.drive(Tick(S + S / 30)).expect("drive");
    assert_eq!(v.played_from(), None, "held at its place");
    v.transport_mut().set_follow(Follow::Page);
    v.drive(Tick(S + S / 15)).expect("drive");
    assert_eq!(v.played_from(), Some(Tick(S)), "turning pages: from where play began");
}

#[test]
fn a_loop_play_wraps_within_the_selection_until_paused() {
    let mut v = view(0.0, 10.0);
    let clock = ManualPlayClock::new();
    v.set_cursor(Some(Tick(5 * S)));
    assert!(!v.play_loop(), "no range: nothing to loop");
    assert_eq!(speed(&v), None);
    v.select(Selection::range_only(span(2 * S, 3 * S)));
    assert!(v.play_loop());
    assert!(v.transport().is_looping());
    assert_eq!(v.cursor(), Some(Tick(2 * S)), "a loop starts at the range's start");
    assert_eq!(v.loop_span(), Some(span(2 * S, 3 * S)));
    v.advance(&on(&clock), None).expect("advance");
    clock.step(FloatSecs::of(0.75));
    v.advance(&on(&clock), None).expect("advance");
    assert_eq!(v.cursor(), Some(Tick(2 * S + 3 * S / 4)));
    clock.step(FloatSecs::of(0.5));
    v.advance(&on(&clock), None).expect("advance");
    assert_eq!(v.cursor(), Some(Tick(2 * S + S / 4)), "past the end it goes on from the start");
    assert_eq!(speed(&v), Some(1), "and plays on");
    clock.step(FloatSecs::of(0.5));
    v.advance(&on(&clock), None).expect("advance");
    assert_eq!(v.cursor(), Some(Tick(2 * S + 3 * S / 4)), "and no time is lost at the wrap");
    v.transport_mut().forward();
    assert!(v.transport().is_looping(), "a speed step keeps the loop");
    v.transport_mut().play_pause();
    assert!(!v.transport().is_looping(), "a pause ends it");
    assert_eq!(v.loop_span(), None);
}

#[test]
fn a_selection_changed_while_looping_loops_the_new_range() {
    let mut v = view(0.0, 10.0);
    let clock = ManualPlayClock::new();
    v.select(Selection::range_only(span(2 * S, 3 * S)));
    v.play_loop();
    v.advance(&on(&clock), None).expect("advance");
    clock.step(FloatSecs::of(0.25));
    v.advance(&on(&clock), None).expect("advance");
    v.select(Selection::range_only(span(6 * S, 8 * S)));
    clock.step(FloatSecs::of(0.25));
    v.advance(&on(&clock), None).expect("advance");
    assert_eq!(v.cursor(), Some(Tick(6 * S)), "outside the new range: its start");
    clock.step(FloatSecs::of(2.5));
    v.advance(&on(&clock), None).expect("advance");
    assert_eq!(v.cursor(), Some(Tick(6 * S + S / 2)), "wraps at the new end");
    v.select(Selection::default());
    clock.step(FloatSecs::of(0.5));
    v.advance(&on(&clock), None).expect("advance");
    assert!(!v.transport().is_looping(), "a selection without a range ends the loop");
    assert_eq!(speed(&v), Some(1), "play goes on");
    clock.step(FloatSecs::of(3.0));
    v.advance(&on(&clock), None).expect("advance");
    assert_eq!(v.cursor(), Some(Tick(10 * S)), "past the old end");
}

#[test]
fn a_loop_backward_wraps_at_the_start_and_the_host_hears_where_to_seek() {
    let mut v = view(0.0, 10.0);
    v.transport_mut().set_source(PlaySource::Host);
    v.transport_mut().reverse();
    v.select(Selection::range_only(span(2 * S, 4 * S)));
    assert!(v.play_loop());
    assert_eq!(speed(&v), Some(-1), "the speed stays");
    assert_eq!(v.cursor(), Some(Tick(4 * S)), "backward, a loop starts at the end");
    assert_eq!(v.loop_seek(Tick(3 * S)), None, "inside: plays on");
    assert_eq!(v.loop_seek(Tick(2 * S)), Some(Tick(4 * S)), "at the start: back to the end");
    assert_eq!(v.loop_seek(Tick(5 * S)), Some(Tick(4 * S)), "past the end: to it");
    v.transport_mut().forward();
    assert_eq!(speed(&v), Some(1), "L from backward real time: forward");
    assert_eq!(v.loop_seek(Tick(4 * S)), Some(Tick(2 * S)), "forward at the end: back to the start");
    assert_eq!(v.loop_seek(Tick(S)), Some(Tick(2 * S)), "before the start: to it");
    assert!(v.toggle_loop(), "the loop key stops a loop");
    assert_eq!((speed(&v), v.loop_seek(Tick(9 * S))), (None, None));
}

/// TL-237: Stop pauses and puts the playhead back where the last play began, kept over a pause; a cursor the person
/// puts while paused is the new start, and one put while playing is where play began.
#[test]
fn stop_puts_the_playhead_back_where_play_began() {
    let mut v = view(0.0, 10.0);
    let clock = ManualPlayClock::new();
    v.set_cursor(Some(Tick(2 * S)));
    assert_eq!(v.stop_to(), None, "nothing played yet");
    assert!(!v.stop().expect("stop"), "Stop before any play changes nothing");
    v.transport_mut().play_pause();
    v.advance(&on(&clock), None).expect("advance");
    clock.step(FloatSecs::of(1.5));
    v.advance(&on(&clock), None).expect("advance");
    assert_eq!(v.cursor(), Some(Tick(3 * S + S / 2)));
    v.transport_mut().pause();
    assert_eq!(v.stop_to(), Some(Tick(2 * S)), "a pause keeps where play began");
    assert!(v.stop().expect("stop"));
    assert_eq!((v.cursor(), speed(&v)), (Some(Tick(2 * S)), None), "back at the start, paused");
    assert!(!v.stop().expect("stop"), "a second Stop changes nothing");

    v.transport_mut().play_pause();
    v.advance(&on(&clock), None).expect("advance");
    v.set_cursor(Some(Tick(5 * S)));
    v.advance(&on(&clock), None).expect("advance");
    clock.step(FloatSecs::of(1.0));
    v.advance(&on(&clock), None).expect("advance");
    assert!(v.stop().expect("stop"), "Stop while playing");
    assert_eq!(
        (v.cursor(), speed(&v)),
        (Some(Tick(5 * S)), None),
        "back where the person put the cursor while playing"
    );

    v.set_cursor(Some(Tick(7 * S)));
    assert_eq!(v.stop_to(), None, "a cursor put while paused drops the start");
}

/// TL-237: Stop brings a play start the window left back into view, and on a host's player it is a seek there.
#[test]
fn stop_brings_the_start_into_view_on_the_hosts_player_too() {
    let mut v = view(0.0, 2.0);
    v.transport_mut().set_source(PlaySource::Host);
    v.set_following(false).expect("follow off");
    v.set_cursor(Some(Tick(S / 2)));
    v.transport_mut().play_pause();
    v.drive(Tick(S / 2)).expect("drive");
    v.drive(Tick(30 * S)).expect("drive");
    v.pan(FloatSecs::of(29.0)).expect("pan");
    assert!(v.visible().expect("visible").start() > Tick(S), "the start is out of view");
    assert!(v.stop().expect("stop"));
    assert_eq!(v.cursor(), Some(Tick(S / 2)));
    let shown = v.visible().expect("visible");
    assert!(shown.start() <= Tick(S / 2) && Tick(S / 2) <= shown.end(), "in view again: {shown:?}");
}

/// A view 10 s wide with stretches of 1 to 2 s, 4 to 5 s and 5 to 6 s, the last two touching.
fn stretched() -> eventfull_view::ViewState {
    let mut v = view(0.0, 10.0);
    v.set_stretches(&std::sync::Arc::new([span(S, 2 * S), span(4 * S, 5 * S), span(5 * S, 6 * S)].into_iter().collect()));
    v
}

/// Plays `v` by steps of 0.3 s until it pauses.
fn play_out(v: &mut eventfull_view::ViewState) -> Option<Tick> {
    let clock = ManualPlayClock::new();
    for _ in 0..100 {
        v.advance(&on(&clock), Some(span(0, 9 * S))).expect("advance");
        if speed(v).is_none() {
            break;
        }
        clock.step(FloatSecs::of(0.3));
    }
    assert_eq!(speed(v), None, "it pauses");
    v.cursor()
}

/// TL-359: a play to a stretch's end stops where nothing goes on, and pressed again goes on with the next.
#[test]
fn a_stretch_play_stops_at_the_end_of_each() {
    let mut v = stretched();
    v.set_cursor(Some(Tick(0)));
    for want in [2 * S, 6 * S, 2 * S] {
        assert!(v.play_stretch().expect("a play"));
        assert!(v.transport().plays_stretch());
        assert_eq!(play_out(&mut v), Some(Tick(want)), "the last one's end starts at the first again");
        assert!(!v.transport().plays_stretch(), "paused");
    }
    v.transport_mut().play(Speed::REVERSE);
    v.set_cursor(Some(Tick(5 * S)));
    assert!(v.play_stretch().expect("a play"));
    assert_eq!(play_out(&mut v), Some(Tick(4 * S)), "backward to its start");
}

/// TL-359: a second press pauses, a plain play after it runs on past the end, and with nothing recorded nothing plays.
#[test]
fn a_stretch_play_ends_by_a_press_or_a_plain_play() {
    let mut v = stretched();
    v.set_cursor(Some(Tick(S)));
    v.play_stretch().expect("a play");
    v.play_stretch().expect("a pause");
    assert_eq!(speed(&v), None);
    v.transport_mut().play_pause();
    assert!(!v.transport().plays_stretch());
    assert_eq!(play_out(&mut v), Some(Tick(9 * S)), "to the run's end");
    let mut v = view(0.0, 10.0);
    assert!(!v.play_stretch().expect("nothing to play"));
    assert_eq!(speed(&v), None);
}

/// TL-359: play all the way asked for during a play to a stretch's end goes on past it at its speed, and pauses when asked
/// again; the first button's toggle pauses either kind.
#[test]
fn play_through_goes_on_past_the_end_of_a_stretch() {
    let mut v = stretched();
    v.set_cursor(Some(Tick(S)));
    assert!(v.toggle_play().expect("a play"));
    v.transport_mut().forward();
    assert!(v.transport().plays_stretch() && !v.transport().plays_through());
    assert_eq!(v.play_until(), Some(Tick(2 * S)));
    v.toggle_through();
    assert_eq!((speed(&v), v.play_until()), (Some(2), None), "no stop ahead, at the same speed");
    assert!(v.transport().plays_through());
    assert_eq!(play_out(&mut v), Some(Tick(9 * S)), "over the gaps to the run's end");
    v.set_cursor(Some(Tick(S)));
    v.toggle_through();
    v.toggle_through();
    assert_eq!(speed(&v), None, "the second toggle pauses what it started");
    v.toggle_through();
    assert!(v.toggle_play().expect("a pause"));
    assert_eq!(speed(&v), None, "the first pauses it too");
}

/// TL-359: a loop is neither kind of play: play all the way ends it and goes on, the first button's toggle pauses it.
#[test]
fn play_through_ends_a_loop_and_goes_on() {
    let mut v = stretched();
    v.select(Selection::range_only(span(S, 2 * S)));
    assert!(v.play_loop());
    assert!(!v.transport().plays_through());
    v.toggle_through();
    assert!(v.transport().plays_through() && !v.transport().is_looping());
    assert!(v.play_loop());
    v.toggle_play().expect("a pause");
    assert_eq!((speed(&v), v.transport().is_looping()), (None, false));
}

/// TL-359: the jumps step through every start and end, and before the first one to the run's start.
#[test]
fn the_jumps_step_through_starts_and_ends() {
    let mut v = stretched();
    let run = Some(span(S / 2, 9 * S));
    v.set_cursor(Some(Tick(0)));
    for want in [S, 2 * S, 4 * S, 6 * S] {
        assert!(v.jump_stretch(true, EdgesOf::Together, run).expect("a jump"));
        assert_eq!(v.cursor(), Some(Tick(want)));
    }
    assert!(!v.jump_stretch(true, EdgesOf::Together, run).expect("none ahead"));
    for want in [4 * S, 2 * S, S, S / 2] {
        assert!(v.jump_stretch(false, EdgesOf::Together, run).expect("a jump"));
        assert_eq!(v.cursor(), Some(Tick(want)));
    }
    assert!(!v.jump_stretch(false, EdgesOf::Together, run).expect("at the run's start"));
}

/// A view 10 s wide with `lanes`, each its recorded stretches in seconds; one ending at [REC] is still written.
fn lanes_of(lanes: &[&[(i64, i64)]]) -> eventfull_view::ViewState {
    let s = |t: i64| if t == REC { i64::MAX } else { t * S };
    let lanes: Vec<Spans> = lanes.iter().map(|l| l.iter().map(|&(a, b)| span(s(a), s(b))).collect()).collect();
    let together: Spans = lanes.iter().flat_map(|l| l.as_slice().iter().copied()).collect();
    let mut v = view(0.0, 10.0);
    v.set_lane_edges(&std::sync::Arc::new(LaneEdges::new(lanes.iter(), &together)));
    v.set_stretches(&std::sync::Arc::new(together));
    v
}

/// The end of a stretch still written, in [lanes_of].
const REC: i64 = i64::MAX;

/// Where jumps of `of` from `at` lead, in seconds, the `later` way until none is left.
fn jumps(v: &mut eventfull_view::ViewState, (later, of): (bool, EdgesOf), at: i64) -> Vec<i64> {
    v.set_cursor(Some(Tick(at * S)));
    let mut out = Vec::new();
    while v.jump_stretch(later, of, Some(span(0, 9 * S))).expect("a jump") {
        out.push(v.cursor().expect("a playhead").0 / S);
        assert!(out.len() < 20, "it ends: {out:?}");
    }
    out
}

/// TL-359: where one lane stops while another records on, the jump by all lanes passes it and the one by any lane stops
/// there, both ways; lanes that start or end together are one stop, and one still written ends where the run does now.
#[test]
fn the_jump_by_any_lane_stops_where_one_starts_or_ends() {
    let mut v = lanes_of(&[&[(1, 3), (4, 8)], &[(1, 6)], &[(6, 8)]]);
    assert_eq!(jumps(&mut v, (true, EdgesOf::Together), 0), [1, 8]);
    assert_eq!(jumps(&mut v, (true, EdgesOf::AnyLane), 0), [1, 3, 4, 6, 8]);
    assert_eq!(jumps(&mut v, (false, EdgesOf::Together), 9), [8, 1, 0], "the run's start last");
    assert_eq!(jumps(&mut v, (false, EdgesOf::AnyLane), 9), [8, 6, 4, 3, 1, 0]);
    let mut v = lanes_of(&[&[(1, REC)], &[(1, 3)]]);
    assert_eq!(jumps(&mut v, (true, EdgesOf::Together), 0), [1, 9]);
    assert_eq!(jumps(&mut v, (true, EdgesOf::AnyLane), 0), [1, 3, 9], "the live edge last");
    let mut v = view(0.0, 10.0);
    v.set_stretches(&std::sync::Arc::new([span(i64::MIN, i64::MAX)].into_iter().collect()));
    v.set_lane_edges(&std::sync::Arc::new(LaneEdges::new(std::iter::once(&**v.stretches()), v.stretches())));
    assert_eq!(jumps(&mut v, (false, EdgesOf::AnyLane), 5), [0], "no start known: the run's");
}

/// TL-359: while it plays, the jump back by any lane passes an edge crossed less than half a second ago.
#[test]
fn the_jump_by_any_lane_passes_the_edge_just_crossed() {
    let mut v = lanes_of(&[&[(1, 8)], &[(1, 3)]]);
    v.set_cursor(Some(Tick(3 * S + S / 4)));
    assert_eq!(v.stretch_edge(false, EdgesOf::AnyLane, None), Some(Tick(3 * S)), "paused");
    v.transport_mut().play(Speed::FORWARD);
    assert_eq!(v.stretch_edge(false, EdgesOf::AnyLane, None), Some(Tick(S)), "playing");
}

/// TL-197: follow that takes the window while it plays eases it to its place; the playhead goes on evenly.
#[test]
fn follow_eases_as_it_takes_the_window() {
    let mut v = view(0.0, 10.0);
    let clock = ManualPlayClock::new();
    v.set_following(false).expect("follow off");
    v.set_glide_length(std::time::Duration::from_millis(200));
    v.set_cursor(Some(Tick(8 * S)));
    v.transport_mut().play(Speed::FORWARD);
    v.advance(&on(&clock), None).expect("advance");
    v.set_following(true).expect("follow on");
    let mut last = v.window().start().get();
    assert!(last < 0.5, "it stands where it stood: {last}");
    for _ in 0..40 {
        clock.step(FloatSecs::of(0.01));
        v.glide(std::time::Duration::from_millis(10)).expect("glide");
        v.advance(&on(&clock), None).expect("advance");
        let now = v.window().start().get();
        assert!((-1e-9..0.6).contains(&(now - last)), "from {last} to {now} in one frame");
        last = now;
    }
    let at = v.cursor().expect("a playhead").0 as f64 / 1e9;
    assert!(close(v.window().center().get(), at), "then at its place: {:?}", v.window());
}

/// TL-359: with no playhead placed, a rewind to a start the view begins before is no way back.
#[test]
fn a_rewind_with_no_playhead_goes_back_only() {
    let mut v = view(10.0, 10.0);
    let begins = v.visible().expect("it shows a span").start();
    assert!(v.stands_off(Tick(begins.0 - S)), "the start lies before the view");
    assert!(!v.stands_off(begins), "play would start there");
    assert!(!v.stands_off(Tick(begins.0 + S)), "the start lies in the view");
    v.set_cursor(Some(begins));
    assert!(v.stands_off(Tick(begins.0 + S)), "a playhead before the start goes to it");
}
