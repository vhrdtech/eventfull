//! The cursor and the replay transport in the timeline (API-1, API-3, IX-15, IX-21): a playhead on a manual clock,
//! follow, the J / K / L keys, loop play (TL-212), a playhead the host drives, and what a frame tells the host; the
//! transport's part of the readout bar, its buttons, its speed menu and its disabled state (TL-237).

use std::sync::Arc;
use std::time::Duration;

use egui::{Key, Modifiers, Pos2, Rect, pos2, vec2};
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use egui_kittest::{Harness, SnapshotOptions};
use eventfull_samples::store::SampleStore;
use eventfull_store::LaneTrack;
use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan};
use eventfull_timeline::theme::Theme;
use eventfull_timeline::widget::{Frame, SETTINGS_LABEL, Timeline, TimelineResponse};
use eventfull_timeline::window::bar::BarParts;
use eventfull_timeline::window::transport::{
    BACK_LABEL, LOOP_LABEL, NEXT_LABEL, PAUSE_LABEL, PLAY_LABEL, POSITION_LABEL, SLOWER_LABEL, SPEED_LABEL, STOP_LABEL, THROUGH_LABEL,
    TransportBar,
};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::edit::KeyChord;
use eventfull_view::ruler::RulerStyle;
use eventfull_view::shape::SelectTool;
use eventfull_view::{
    CursorBy, Follow, FollowStyle, LayoutOwned, ManualPlayClock, Orientation, PlaySource, Selection, Speed, ViewState, Window,
};

use crate::cpu_harness;

const SIZE: [f32; 2] = [1000.0, 500.0];
const S: i64 = 1_000_000_000;
/// The run play stops at.
const RUN_NS: i64 = 10 * S;
/// What the manual clock moves each frame.
const FRAME_S: f64 = 0.25;

struct State {
    sample: SampleStore,
    timeline: Option<Timeline>,
    view: ViewState,
    layout: LayoutOwned,
    clock: ManualPlayClock,
    /// The host's player in [PlaySource::Host]: where it puts the playhead before each frame.
    host: Option<Tick>,
    /// Why the host says nothing can play.
    blocked: Option<String>,
    responses: Vec<TimelineResponse>,
}

/// The timeline over `window_s`, a jump of its window at once: these tests tell where the window ends up.
fn harness(window_s: (f64, f64)) -> Harness<'static, State> {
    harness_gliding(window_s, Duration::ZERO)
}

/// The timeline over `window_s`, a jump of its window over `glide`.
fn harness_gliding(window_s: (f64, f64), glide: Duration) -> Harness<'static, State> {
    let clock = eventfull_samples::ns_clock().expect("clock");
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(window_s.0), FloatSecs::of(window_s.1)).expect("window");
    let state = State {
        sample: SampleStore::new(11).expect("sample store"),
        timeline: None,
        view: ViewState::new(clock, window).expect("view"),
        layout: LayoutOwned::new("transport"),
        clock: ManualPlayClock::new(),
        host: None,
        blocked: None,
        responses: Vec::new(),
    };
    let mut theme = Theme::of(eventfull_timeline::theme::Mode::Light);
    theme.motion.glide = glide;
    cpu_harness().with_size(vec2(SIZE[0], SIZE[1])).with_step_dt(1.0 / 60.0).build_ui_state(
        move |ui, s: &mut State| {
            if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
                return;
            }
            let timeline = s.timeline.get_or_insert_with(|| {
                let mut t = Timeline::new(Arc::clone(&s.sample.store), ui.ctx(), &s.view);
                t.set_play_clock(Arc::new(s.clock.clone()));
                t
            });
            if let Some(t) = s.host {
                s.view.drive(t).expect("drive");
            }
            timeline.set_play_blocked(s.blocked.clone());
            let rect = Rect::from_min_size(ui.min_rect().min, vec2(SIZE[0], SIZE[1]));
            let frame = Frame {
                title: "transport",
                clock_name: "host · 1 ns",
                markers: &[],
                run: TickSpan::new(Tick(0), Tick(RUN_NS)),
                narrow_ruler: NarrowRuler::AsSet,
            };
            let r = timeline.show(ui, rect, &theme, &mut s.view, &mut s.layout, &frame, None).expect("a frame");
            s.responses.push(r);
        },
        state,
    )
}

fn settle(h: &mut Harness<'_, State>) {
    for _ in 0..8 {
        h.step();
        if h.state_mut().timeline.as_mut().is_some_and(|t| t.settled()) {
            h.step();
            h.state_mut().responses.clear();
            return;
        }
    }
    panic!("the timeline did not settle");
}

/// Moves the manual clock on and steps, a frame for each queued event; the last frame's response with what any of
/// them told the host.
fn tick(h: &mut Harness<'_, State>) -> TimelineResponse {
    h.state().clock.step(FloatSecs::of(FRAME_S));
    h.step();
    let frames = core::mem::take(&mut h.state_mut().responses);
    let changed = frames.iter().any(|r| r.transport_changed);
    let click = frames.iter().rev().find_map(|r| r.click);
    let moved = frames.iter().rev().find_map(|r| r.cursor_moved);
    let mut last = frames.into_iter().last().expect("a frame ran");
    last.transport_changed = changed;
    last.click = click;
    last.cursor_moved = moved;
    last
}

fn cursor_s(h: &Harness<'_, State>) -> f64 {
    #[expect(clippy::cast_precision_loss, reason = "test ticks are small")]
    h.state().view.cursor().map_or(f64::NAN, |t| t.0 as f64 / 1e9)
}

#[test]
fn a_manual_clock_plays_the_playhead_and_follow_turns_the_page() {
    let mut h = harness((0.0, 2.0));
    settle(&mut h);
    h.state_mut().layout.follow = FollowStyle::Page;
    h.state_mut().view.set_cursor(Some(Tick(S)));
    h.key_press(Key::L);
    let r = tick(&mut h);
    assert!(r.transport_changed, "L plays");
    assert_eq!(h.state().view.transport().playing(), Some(Speed::FORWARD));
    let r = tick(&mut h);
    assert_eq!(r.cursor_moved.map(|m| m.by), Some(CursorBy::Playhead), "the playhead moves the cursor");
    assert!((cursor_s(&h) - 1.25).abs() < 1e-9, "a quarter second a frame: {}", cursor_s(&h));
    assert!(r.window.ruler.cursor.is_some(), "the ruler flags the playhead");
    for _ in 0..3 {
        tick(&mut h);
    }
    assert!((cursor_s(&h) - 2.0).abs() < 1e-9);
    assert_eq!(h.state().view.window().start().get(), 0.0, "in view: the page stays");
    tick(&mut h);
    let w = h.state().view.window();
    assert!(
        (w.start().get() - (2.25 - eventfull_view::FOLLOW_PAGE_LEAD * 2.0)).abs() < 1e-9,
        "a page turn: {w:?}"
    );
    assert!((w.span().get() - 2.0).abs() < 1e-9, "the zoom stays");
    h.state_mut().layout.follow = FollowStyle::Scroll;
    tick(&mut h);
    let w = h.state().view.window();
    assert!((w.center().get() - 2.5).abs() < 1e-9, "at the default place, the middle: {w:?}");
    for _ in 0..40 {
        tick(&mut h);
    }
    assert!((cursor_s(&h) - 10.0).abs() < 1e-9, "play stops at the run's end: {}", cursor_s(&h));
    assert_eq!(h.state().view.transport().playing(), None);
}

/// TL-212: Ctrl+L loops the selected range on the own clock, the ruler marks the loop, a changed range loops anew,
/// and Ctrl+L again stops it.
#[test]
fn ctrl_l_loops_the_selection_and_the_ruler_marks_it() {
    let mut h = harness((0.0, 4.0));
    settle(&mut h);
    let ctrl_l = |h: &mut Harness<'_, State>| h.key_press_modifiers(egui::Modifiers::COMMAND, Key::L);
    ctrl_l(&mut h);
    let r = tick(&mut h);
    assert!(!r.transport_changed, "no range: nothing loops");
    let range = TickSpan::new(Tick(S), Tick(S + 3 * S / 4)).expect("ordered");
    h.state_mut().view.select(Selection::range_only(range));
    ctrl_l(&mut h);
    let r = tick(&mut h);
    assert!(r.transport_changed, "Ctrl+L loops");
    assert!(h.state().view.transport().is_looping());
    let mut seen = Vec::new();
    for _ in 0..8 {
        let r = tick(&mut h);
        assert!(r.window.ruler.cursor.as_ref().is_some_and(|c| c.looping), "the playhead's flag marks the loop");
        assert!(r.window.ruler.selection.as_ref().is_some_and(|s| s.looping), "so does the selection");
        seen.push(cursor_s(&h));
    }
    assert!(seen.iter().all(|s| (1.0..1.75).contains(s)), "inside the range: {seen:?}");
    assert!(seen.windows(2).any(|w| w[1] < w[0]), "it wraps: {seen:?}");
    h.state_mut()
        .view
        .select(Selection::range_only(TickSpan::new(Tick(3 * S), Tick(4 * S)).expect("ordered")));
    tick(&mut h);
    tick(&mut h);
    assert!((3.0..4.0).contains(&cursor_s(&h)), "a new range loops there: {}", cursor_s(&h));
    ctrl_l(&mut h);
    let r = tick(&mut h);
    assert!(r.transport_changed);
    assert_eq!(h.state().view.transport().playing(), None, "Ctrl+L again stops");
    assert!(r.window.ruler.cursor.as_ref().is_some_and(|c| !c.looping), "no loop mark");
}

#[test]
fn keys_step_the_speed_and_a_drag_leaves_follow() {
    let mut h = harness((0.0, 4.0));
    settle(&mut h);
    let speed = |h: &Harness<'_, State>| h.state().view.transport().playing().and_then(Speed::whole);
    h.key_press(Key::L);
    tick(&mut h);
    assert_eq!(speed(&h), Some(1), "L plays forward; without a cursor from the window's start");
    h.key_press(Key::L);
    tick(&mut h);
    assert_eq!(speed(&h), Some(2), "L again: one times faster");
    let before = cursor_s(&h);
    tick(&mut h);
    assert!((cursor_s(&h) - before - 2.0 * FRAME_S).abs() < 1e-9, "twice real time");
    h.key_press(Key::J);
    tick(&mut h);
    assert_eq!(speed(&h), Some(1), "J: one times slower");
    h.key_press(Key::J);
    tick(&mut h);
    assert_eq!(speed(&h), Some(-1), "J from real time plays back");
    h.key_press(Key::K);
    let r = tick(&mut h);
    assert!(r.transport_changed);
    assert_eq!(speed(&h), None, "K pauses");
    let at = cursor_s(&h);
    tick(&mut h);
    assert_eq!(cursor_s(&h), at, "paused: the playhead stays");
    h.key_press(Key::Space);
    tick(&mut h);
    assert_eq!(speed(&h), Some(1), "Space plays");
    h.state_mut().layout.follow = FollowStyle::Scroll;
    tick(&mut h);
    let lane = h
        .state()
        .timeline
        .as_ref()
        .and_then(|t| t.lane_rect(h.state().sample.tracks[0]))
        .expect("a lane on screen");
    let press = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::COMMAND,
    };
    // Ctrl-drag scrubs on the lanes, where a plain drag selects
    h.event(egui::Event::ModifiersChanged(egui::Modifiers::COMMAND));
    h.event(egui::Event::PointerMoved(lane.center()));
    h.event(press(lane.center(), true));
    tick(&mut h);
    h.event(egui::Event::PointerMoved(lane.center() + vec2(-200.0, 0.0)));
    tick(&mut h);
    h.event(press(lane.center() + vec2(-200.0, 0.0), false));
    h.event(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
    tick(&mut h);
    assert!(h.state().view.transport().is_detached(), "a drag leaves follow");
    let w = h.state().view.window();
    tick(&mut h);
    assert_eq!(h.state().view.window(), w, "detached: the window stays while the playhead moves");
    h.key_press(Key::Space);
    tick(&mut h);
    h.key_press(Key::Space);
    tick(&mut h);
    assert!(!h.state().view.transport().is_detached(), "play takes the view again");
    assert!((h.state().view.window().center().get() - cursor_s(&h)).abs() < 1e-6, "following again");
}

#[test]
fn the_host_drives_the_playhead_and_hears_of_clicks() {
    let mut h = harness((0.0, 2.0));
    settle(&mut h);
    h.state_mut().layout.follow = FollowStyle::Page;
    h.state_mut().view.transport_mut().set_source(PlaySource::Host);
    h.key_press(Key::Space);
    let r = tick(&mut h);
    assert!(r.transport_changed, "the host hears it should play");
    assert_eq!(h.state().view.transport().playing(), Some(Speed::FORWARD));
    for i in 1..=5 {
        h.state_mut().host = Some(Tick(i * S / 2));
        let r = tick(&mut h);
        assert_eq!(r.cursor_moved, None, "a drive is the host's own: no event");
    }
    assert!((cursor_s(&h) - 2.5).abs() < 1e-9, "the host's position, not the manual clock's");
    let w = h.state().view.window();
    assert!(
        (w.start().get() - (2.5 - eventfull_view::FOLLOW_PAGE_LEAD * 2.0)).abs() < 1e-9,
        "follow turns the page: {w:?}"
    );
    h.state_mut().host = None;
    h.key_press(Key::K);
    tick(&mut h);
    let lane = h
        .state()
        .timeline
        .as_ref()
        .and_then(|t| t.lane_rect(h.state().sample.tracks[0]))
        .expect("a lane on screen");
    h.event(egui::Event::PointerMoved(lane.center()));
    h.event(egui::Event::PointerButton {
        pos: lane.center(),
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    h.step();
    h.event(egui::Event::PointerButton {
        pos: lane.center(),
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    let r = tick(&mut h);
    let click = r.click.expect("a click on a lane");
    assert_eq!(Some(click.tick), h.state().view.cursor(), "the click put the cursor");
    assert_eq!(click.track, Some(LaneTrack::of(h.state().sample.tracks[0])));
    assert_eq!(
        r.cursor_moved.map(|m| (m.to, m.by)),
        Some((Some(click.tick), CursorBy::Pointer)),
        "the host seeks its player"
    );
    let centre_s = w.center().get();
    assert!((cursor_s(&h) - centre_s).abs() < 0.01, "the lane's middle: {} {centre_s}", cursor_s(&h));
}

/// The first lane's rect: its left edge and width are the lanes' along time.
fn lane(h: &Harness<'_, State>) -> Rect {
    h.state()
        .timeline
        .as_ref()
        .and_then(|t| t.lane_rect(h.state().sample.tracks[0]))
        .expect("a lane on screen")
}

/// A primary drag from `from` through `to`, a frame each.
fn drag(h: &mut Harness<'_, State>, from: Pos2, to: &[Pos2]) {
    let press = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    h.event(egui::Event::PointerMoved(from));
    h.event(press(from, true));
    tick(h);
    for p in to {
        h.event(egui::Event::PointerMoved(*p));
        tick(h);
    }
    h.event(press(*to.last().unwrap_or(&from), false));
    tick(h);
}

/// Whether the follow button shows follow on.
fn follow_on(h: &Harness<'_, State>) -> bool {
    h.get_by_label(eventfull_timeline::ruler::FOLLOW_LABEL).accesskit_node().toggled() == Some(egui::accesskit::Toggled::True)
}

#[test]
fn the_follow_button_turns_follow_off_and_takes_the_view_back_after_a_pan() {
    let mut h = harness((0.0, 4.0));
    settle(&mut h);
    assert!(follow_on(&h), "follow is on by default");
    h.get_by_label(eventfull_timeline::ruler::FOLLOW_LABEL).click();
    tick(&mut h);
    tick(&mut h);
    assert!(!h.state().view.transport().is_following(), "a click turns it off");
    assert!(!follow_on(&h));
    assert!(h.query_by_label(eventfull_timeline::window::FOLLOW_HANDLE_LABEL).is_none(), "off: no handle");
    h.get_by_label(eventfull_timeline::ruler::FOLLOW_LABEL).click();
    tick(&mut h);
    tick(&mut h);
    assert!(h.state().view.transport().is_following(), "and on again");
    h.key_press(Key::Space);
    tick(&mut h);
    let l = lane(&h);
    drag(&mut h, l.center(), &[l.center() + vec2(-150.0, 0.0)]);
    assert!(h.state().view.transport().is_detached(), "a drag on the lanes lets go");
    assert!(!follow_on(&h), "the button shows it");
    let w = h.state().view.window();
    tick(&mut h);
    assert_eq!(h.state().view.window(), w, "let go: the window stays while the playhead moves");
    h.get_by_label(eventfull_timeline::ruler::FOLLOW_LABEL).click();
    tick(&mut h);
    tick(&mut h);
    assert!(!h.state().view.transport().is_detached(), "a click takes the view back");
    assert!(follow_on(&h));
    assert!(
        (h.state().view.window().center().get() - cursor_s(&h)).abs() < 1e-6,
        "the cursor at the handle's place again"
    );
}

/// The follow button is one of its own below the three ruler styles, as large as the direction and settings buttons,
/// which are all one size (TL-333, TL-334). It covers no text of its head in any style, with time across and down; a
/// head too low for it below the styles has it beside them, and only the narrowest one draws it smaller.
#[test]
fn the_follow_button_stands_below_the_ruler_styles_at_full_size() {
    for o in [Orientation::Horizontal, Orientation::Vertical] {
        for style in RulerStyle::ALL {
            let at = format!("{o:?} {style:?}");
            let mut h = harness((0.0, 4.0));
            h.state_mut().layout.arrangement.orientation = o;
            h.state_mut().layout.ruler_style = style;
            settle(&mut h);
            let rect = |label: &str| h.get_by_label(label).rect();
            let one = rect("time across").size();
            let narrow = o == Orientation::Vertical && style == RulerStyle::Compact;
            // the narrowest corner has no room for the settings button
            let gear = h.query_by_label(SETTINGS_LABEL).map(|_| SETTINGS_LABEL);
            assert!(narrow || gear.is_some(), "{at}: no settings button");
            for other in ["time down"].into_iter().chain(gear) {
                assert!((rect(other).size() - one).length() < 0.6, "{at}: {other} {:?} {one:?}", rect(other).size());
            }
            let head = rect(eventfull_timeline::ruler::HEAD_LABEL);
            let follow = rect(eventfull_timeline::ruler::FOLLOW_LABEL);
            assert!(head.contains_rect(follow), "{at}: {follow:?} in {head:?}");
            let styles = RulerStyle::ALL.map(|s| rect(&format!("ruler style {}", s.letter())));
            for s in styles {
                assert!(head.contains_rect(s) && !s.shrink(0.5).intersects(follow), "{at}: {s:?} {follow:?}");
            }
            assert!(narrow || (follow.size() - one).length() < 0.6, "{at}: {:?} {one:?}", follow.size());
            if o == Orientation::Horizontal && style != RulerStyle::Compact {
                assert!(styles.iter().all(|s| follow.top() >= s.bottom()), "{at}: {follow:?} below {styles:?}");
            }
            for clipped in &h.output().shapes {
                if let egui::Shape::Text(t) = &clipped.shape {
                    let text = Rect::from_min_size(t.pos, t.galley.size());
                    let shown = head.contains(text.min) && !text.is_negative();
                    assert!(!shown || !text.intersects(follow), "{at}: {:?} at {text:?} under {follow:?}", t.galley.text());
                }
            }
        }
    }
}

/// Paused, a pan lets go of follow and takes the playhead off screen; the follow button brings it back at once, at
/// follow's place, with no play needed.
#[test]
fn the_follow_button_brings_a_paused_playhead_back_into_view() {
    let mut h = harness((0.0, 4.0));
    settle(&mut h);
    h.state_mut().view.set_cursor(Some(Tick(S)));
    tick(&mut h);
    let l = lane(&h);
    let press = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Middle,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    // a middle-drag towards earlier time by most of the lanes' width shows later time: the cursor leaves the window
    let to = l.center() - vec2(l.width() * 0.6, 0.0);
    h.event(egui::Event::PointerMoved(l.center()));
    h.event(press(l.center(), true));
    tick(&mut h);
    h.event(egui::Event::PointerMoved(to));
    tick(&mut h);
    h.event(press(to, false));
    tick(&mut h);
    let w = h.state().view.window();
    assert!(h.state().view.transport().is_detached(), "a pan lets go");
    assert!(w.start().get() > cursor_s(&h), "the cursor is off screen: {w:?}");
    h.get_by_label(eventfull_timeline::ruler::FOLLOW_LABEL).click();
    tick(&mut h);
    tick(&mut h);
    assert!(follow_on(&h), "the click takes the view back");
    let w = h.state().view.window();
    let at = (cursor_s(&h) - w.start().get()) / w.span().get();
    assert!((at - 0.5).abs() < 1e-6, "the paused cursor at follow's place again: {at} in {w:?}");
}

#[test]
fn a_drag_on_the_handle_moves_where_follow_holds_the_cursor() {
    let mut h = harness((0.0, 4.0));
    settle(&mut h);
    let l = lane(&h);
    let handle = h.get_by_label(eventfull_timeline::window::FOLLOW_HANDLE_LABEL).rect();
    assert!((handle.center().x - l.center().x).abs() < 1.0, "the handle starts at the middle");
    let to = pos2(l.left() + l.width() * 0.25, handle.center().y);
    drag(&mut h, handle.center(), &[pos2(l.center().x - 40.0, to.y), to]);
    let place = h.state().view.transport().follow_place();
    assert!((place - 0.25).abs() < 0.01, "a quarter in: {place}");
    assert!(!h.state().view.transport().is_detached(), "moving the handle keeps follow");
    h.key_press(Key::Space);
    tick(&mut h);
    tick(&mut h);
    let w = h.state().view.window();
    let at = (cursor_s(&h) - w.start().get()) / w.span().get();
    assert!((at - place).abs() < 1e-6, "playing, the cursor stands at the handle: {at}");
    let handle = h.get_by_label(eventfull_timeline::window::FOLLOW_HANDLE_LABEL).rect();
    assert!((handle.center().x - to.x).abs() < 1.0, "the handle stays where it was put");
}

/// A right-drag zoom off the handle keeps follow and zooms about the handle: the cursor stays at its place.
#[test]
fn a_zoom_keeps_follow_about_the_handle() {
    let mut h = harness((0.0, 4.0));
    settle(&mut h);
    h.key_press(Key::Space);
    tick(&mut h);
    let span = h.state().view.window().span().get();
    let l = lane(&h);
    let from = pos2(l.left() + l.width() * 0.2, l.center().y);
    let press = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Secondary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    h.event(egui::Event::PointerMoved(from));
    h.event(press(from, true));
    tick(&mut h);
    let to = from + vec2(100.0, 0.0);
    h.event(egui::Event::PointerMoved(to));
    tick(&mut h);
    h.event(press(to, false));
    tick(&mut h);
    let w = h.state().view.window();
    assert!(w.span().get() < span * 0.9, "the right-drag zooms in: {} of {span}", w.span().get());
    assert!(!h.state().view.transport().is_detached(), "a zoom keeps follow");
    assert!(follow_on(&h), "the button shows it");
    let at = (cursor_s(&h) - w.start().get()) / w.span().get();
    assert!((at - 0.5).abs() < 1e-6, "the cursor stays at the handle, not the pointer: {at}");
}

/// TL-141: zoomed in and playing, the offset comb holds still while the playhead crosses the page: its offsets count
/// from where play began. Paused, they count from the cursor again. Follow turns pages here: at the default follow
/// place the playhead holds still and the offsets count from it (TL-185).
#[test]
fn the_offset_comb_holds_still_while_playing() {
    use eventfull_view::ruler::{Reference, Scale};
    let offsets = |r: &TimelineResponse| -> Vec<(String, u64)> {
        let labels = r.window.ruler.labels.iter().filter(|l| l.scale == Scale::Offset);
        labels.map(|l| (l.text.clone(), l.along.to_bits())).collect()
    };
    let mut h = harness((0.0, 2.0));
    settle(&mut h);
    h.state_mut().layout.follow = FollowStyle::Page;
    h.state_mut().view.set_cursor(Some(Tick(S / 5)));
    h.key_press(Key::L);
    tick(&mut h);
    let first = tick(&mut h);
    assert_eq!(first.window.ruler.reference, Reference::PlayStart);
    assert!(!offsets(&first).is_empty(), "offsets shown");
    for _ in 0..3 {
        let r = tick(&mut h);
        assert!(r.cursor_moved.is_some(), "the playhead moves");
        assert_eq!(offsets(&r), offsets(&first), "the offset labels hold still");
    }
    h.key_press(Key::K);
    let paused = tick(&mut h);
    assert_eq!(paused.window.ruler.reference, Reference::Cursor);
}

/// TL-185: zoomed in and playing at the default follow place, the page scrolls under the playhead, which holds still:
/// the offsets count from it, so the offset comb holds still with it. A pan lets go of follow; the playhead then
/// crosses the page and the offsets count from where play began (TL-141).
#[test]
fn the_offset_comb_holds_still_with_the_playhead_at_follows_place() {
    use eventfull_view::ruler::{Reference, Scale};
    let offsets = |r: &TimelineResponse| -> Vec<(String, f64)> {
        let labels = r.window.ruler.labels.iter().filter(|l| l.scale == Scale::Offset);
        labels.map(|l| (l.text.clone(), l.along)).collect()
    };
    let still = |a: &[(String, f64)], b: &[(String, f64)]| {
        a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.0 == y.0 && (x.1 - y.1).abs() < 1e-6)
    };
    let mut h = harness((0.0, 0.2));
    settle(&mut h);
    assert_eq!(h.state().view.transport().follow(), Follow::Place, "the default follow");
    h.state_mut().view.set_cursor(Some(Tick(S / 10)));
    h.key_press(Key::L);
    tick(&mut h);
    let first = tick(&mut h);
    assert_eq!(first.window.ruler.reference, Reference::Cursor);
    assert!(!offsets(&first).is_empty(), "offsets shown");
    for _ in 0..3 {
        let r = tick(&mut h);
        assert!(r.cursor_moved.is_some(), "the playhead moves");
        assert!(still(&offsets(&r), &offsets(&first)), "the offset labels hold still: {:?}", offsets(&r));
    }
    let l = lane(&h);
    drag(&mut h, l.center(), &[l.center() + vec2(-120.0, 0.0)]);
    let let_go = tick(&mut h);
    assert!(h.state().view.transport().is_detached(), "the pan lets go of follow");
    assert_eq!(let_go.window.ruler.reference, Reference::PlayStart);
}

/// Clicks the node labelled `label` and runs a frame on the manual clock; that frame's response.
fn click(h: &mut Harness<'_, State>, label: &str) -> TimelineResponse {
    h.get_by_label(label).click();
    tick(h)
}

/// Whether the node labelled `label` is disabled.
fn disabled(h: &Harness<'_, State>, label: &str) -> bool {
    h.get_by_label(label).accesskit_node().is_disabled()
}

/// TL-237: the bar's play button plays from the playhead, its pause holds the playhead, and Stop puts it back where
/// play began, as a seek a host's player follows.
#[test]
fn the_bars_play_button_plays_pause_holds_and_stop_goes_back() {
    let mut h = harness((0.0, 4.0));
    settle(&mut h);
    h.state_mut().view.set_cursor(Some(Tick(S)));
    tick(&mut h);
    h.get_by_label(&format!("{POSITION_LABEL} 0:01.000 / 0:10.000"));
    assert!(disabled(&h, STOP_LABEL), "nothing played yet: Stop has nothing to go back to");
    let r = click(&mut h, PLAY_LABEL);
    assert!(r.transport_changed, "the click plays");
    assert_eq!(h.state().view.transport().playing(), Some(Speed::FORWARD));
    // play starts on the frame after the click's
    tick(&mut h);
    tick(&mut h);
    assert!((cursor_s(&h) - 1.25).abs() < 1e-9, "the playhead moves: {}", cursor_s(&h));
    h.get_by_label(&format!("{POSITION_LABEL} 0:01.250 / 0:10.000"));
    let r = click(&mut h, PAUSE_LABEL);
    assert!(r.transport_changed, "the click pauses");
    let held = cursor_s(&h);
    for _ in 0..3 {
        tick(&mut h);
    }
    assert_eq!(h.state().view.transport().playing(), None);
    assert_eq!(cursor_s(&h), held, "pause holds the playhead");
    let r = click(&mut h, STOP_LABEL);
    assert!((cursor_s(&h) - 1.0).abs() < 1e-9, "Stop goes back where play began: {}", cursor_s(&h));
    assert_eq!(r.cursor_moved.map(|m| m.by), Some(CursorBy::Pointer), "a seek for a host's player");
    tick(&mut h);
    assert!(disabled(&h, STOP_LABEL), "at the play start: nothing to go back to");
}

/// TL-379: while the host's player waits for another PC the bar says for what, and takes the words away after.
#[test]
fn the_bar_says_what_the_hosts_player_waits_for() {
    let mut h = harness((0.0, 4.0));
    settle(&mut h);
    h.state_mut().view.transport_mut().set_source(PlaySource::Host);
    let words = |why| eventfull_view::away::player_words(why);
    let (coming, lost) = (words(eventfull_store::Missed::NotHere), words(eventfull_store::Missed::Link));
    for (why, said, not_said) in [
        (Some(eventfull_store::Missed::NotHere), Some(coming), Some(lost)),
        (Some(eventfull_store::Missed::Link), Some(lost), Some(coming)),
        (None, None, Some(coming)),
    ] {
        h.state_mut().view.transport_mut().set_waiting(why);
        tick(&mut h);
        tick(&mut h);
        if let Some(said) = said {
            h.get_by_label(said);
        }
        assert!(not_said.is_none_or(|n| h.query_by_label(n).is_none()), "{why:?}: only its own words");
        h.get_by_label(PLAY_LABEL);
    }
}

/// TL-359: the jumps put the playhead at the end and the start of what is recorded, in view, by their buttons and
/// keys, and leave play as it is; each is off where it goes nowhere.
#[test]
fn the_jumps_go_to_the_recordings_ends() {
    let mut h = harness((4.0, 8.0));
    settle(&mut h);
    h.state_mut().view.set_cursor(Some(Tick(5 * S)));
    tick(&mut h);
    click(&mut h, BACK_LABEL);
    // the window's glide first
    h.run_steps(60);
    settle(&mut h);
    assert!(cursor_s(&h).abs() < 1e-9, "at the start: {}", cursor_s(&h));
    let shown = h.state().view.visible().expect("a window");
    assert!(shown.contains(Tick(0)), "the start is in view: {shown:?}");
    assert_eq!(h.state().view.transport().playing(), None, "still paused");
    assert!(disabled(&h, BACK_LABEL) && !disabled(&h, NEXT_LABEL), "nothing before the start");
    h.key_press_modifiers(Modifiers::SHIFT, Key::CloseBracket);
    tick(&mut h);
    h.run_steps(60);
    settle(&mut h);
    let end = cursor_s(&h);
    assert!(end > 5.0, "at the end of what is recorded: {end}");
    let shown = h.state().view.visible().expect("a window");
    assert!(shown.contains(h.state().view.cursor().expect("a playhead")), "in view: {shown:?}");
    assert!(disabled(&h, NEXT_LABEL), "nothing after the end");
    let mut says = |text: &str| assert!(tooltip_holds(&mut h, BACK_LABEL, text), "the tooltip says {text}");
    says("Click: back to where recording starts or ends on all lanes.");
    says("Shift+Click: to the nearest start or end on any one lane. (Ctrl+Shift+[)");
    says("Ctrl+Click: to the run's start.");
}

/// TL-237: the speed menu plays at the speed picked, backward too, and the button shows it.
#[test]
fn the_speed_menu_plays_at_the_speed_picked() {
    let mut h = harness((0.0, 4.0));
    settle(&mut h);
    h.state_mut().view.set_cursor(Some(Tick(4 * S)));
    tick(&mut h);
    let r = pick_speed(&mut h, "2\u{d7}");
    assert_eq!(h.state().view.transport().playing().and_then(Speed::whole), Some(2));
    assert!(r.transport_changed);
    h.get_by_label_contains(&format!("{SPEED_LABEL} 2\u{d7}"));
    pick_speed(&mut h, "\u{2212}1\u{d7}");
    assert_eq!(h.state().view.transport().playing().and_then(Speed::whole), Some(-1), "backward");
    let before = cursor_s(&h);
    tick(&mut h);
    assert!((before - cursor_s(&h) - FRAME_S).abs() < 1e-9, "the playhead runs back");
}

/// TL-397: Shift+J goes below real time and the bar says the speed, the menu picks one, and at the slowest its step is off
/// with the reason.
#[test]
fn slow_play_by_key_and_menu_says_its_speed_and_its_end() {
    let mut h = harness((0.0, 4.0));
    settle(&mut h);
    let slower = |h: &mut Harness<'_, State>| {
        h.key_press_modifiers(Modifiers::SHIFT, Key::J);
        tick(h);
    };
    slower(&mut h);
    h.get_by_label(&format!("{SPEED_LABEL} 1/2\u{d7}"));
    slower(&mut h);
    h.get_by_label(&format!("{SPEED_LABEL} 1/5\u{d7}"));
    h.key_press(Key::J);
    tick(&mut h);
    h.get_by_label(&format!("{SPEED_LABEL} \u{2212}1/5\u{d7}"));
    pick_speed(&mut h, "1 \u{b5}s/s");
    h.get_by_label(&format!("{SPEED_LABEL} 1 \u{b5}s/s"));
    pick_speed(&mut h, "1 ns/s");
    assert_eq!(h.state().view.transport().playing(), Some(Speed::SLOWEST));
    slower(&mut h);
    assert_eq!(h.state().view.transport().playing(), Some(Speed::SLOWEST), "there is no slower one");
    h.get_by_label_contains(SPEED_LABEL).click();
    h.run_steps(2);
    let step = format!("{SLOWER_LABEL} Shift+J");
    assert!(disabled(&h, &step));
    assert!(tooltip_holds(&mut h, &step, "1 ns of data per second is the slowest."));
}

/// TL-397: a host's player that has not said it plays below real time has those speeds off, with the reason.
#[test]
fn a_player_of_whole_speeds_has_the_slow_ones_off() {
    let mut h = harness((0.0, 4.0));
    settle(&mut h);
    h.state_mut().view.transport_mut().set_source(PlaySource::Host);
    tick(&mut h);
    h.get_by_label_contains(SPEED_LABEL).click();
    h.run_steps(2);
    assert!(disabled(&h, "1 ms/s") && !disabled(&h, "2\u{d7}"));
    assert!(tooltip_holds(&mut h, "1 ms/s", "no slower than real time"));
}

/// Opens the speed menu and picks the speed written `speed`; the frames' response.
fn pick_speed(h: &mut Harness<'_, State>, speed: &str) -> TimelineResponse {
    h.get_by_label_contains(SPEED_LABEL).click();
    // the menu lays itself out on its first frame
    h.run_steps(2);
    // the slow speeds are below the whole ones: the list glides there
    h.get_by_label(speed).scroll_to_me();
    h.run_steps(40);
    h.get_by_label(speed).click();
    h.run_steps(2);
    tick(h)
}

/// TL-237: the loop button is disabled until a range is selected, then loops it, and stops the loop again.
#[test]
fn the_loop_button_loops_the_selected_range() {
    let mut h = harness((0.0, 4.0));
    settle(&mut h);
    assert!(disabled(&h, LOOP_LABEL), "no range: nothing to loop");
    let range = TickSpan::new(Tick(S), Tick(2 * S)).expect("ordered");
    h.state_mut().view.select(Selection::range_only(range));
    tick(&mut h);
    assert!(!disabled(&h, LOOP_LABEL));
    let r = click(&mut h, LOOP_LABEL);
    assert!(r.transport_changed);
    assert!(h.state().view.transport().is_looping());
    tick(&mut h);
    let toggled = h.get_by_label(LOOP_LABEL).accesskit_node().toggled();
    assert_eq!(toggled, Some(egui::accesskit::Toggled::True), "the button shows the loop on");
    click(&mut h, LOOP_LABEL);
    assert!(!h.state().view.transport().is_looping(), "the click again stops the loop");
}

/// TL-237: while the host says nothing can play, play pauses, the play button is disabled with the reason in its
/// tooltip, and neither its click nor Space plays; Stop still works.
#[test]
fn a_blocked_play_disables_the_button_and_says_why() {
    let mut h = harness((0.0, 4.0));
    settle(&mut h);
    h.state_mut().view.set_cursor(Some(Tick(S)));
    h.key_press(Key::Space);
    tick(&mut h);
    tick(&mut h);
    assert!(h.state().view.transport().playing().is_some(), "Space plays");
    let why = "no sound device: pick one in Settings";
    h.state_mut().blocked = Some(why.to_owned());
    let r = tick(&mut h);
    assert!(r.transport_changed, "the block pauses play");
    assert_eq!(h.state().view.transport().playing(), None);
    assert!(disabled(&h, PLAY_LABEL), "the play button is disabled");
    assert!(disabled(&h, &format!("{SPEED_LABEL} 1\u{d7}")), "so is the speed");
    click(&mut h, PLAY_LABEL);
    h.key_press(Key::Space);
    tick(&mut h);
    h.key_press(Key::L);
    tick(&mut h);
    assert_eq!(h.state().view.transport().playing(), None, "neither the click nor a key plays");
    let at = h.get_by_label(PLAY_LABEL).rect().center();
    // away first: egui keeps a clicked widget's tooltip shut until the pointer leaves it
    h.hover_at(pos2(SIZE[0] / 2.0, SIZE[1] / 2.0));
    h.step();
    h.hover_at(at);
    // past the tooltip's delay in the harness's own time
    h.run_steps(40);
    assert!(
        h.query_by_label_contains(&format!("Off: nothing can play: {why}")).is_some(),
        "the tooltip says why"
    );
    click(&mut h, STOP_LABEL);
    assert!((cursor_s(&h) - 1.0).abs() < 1e-9, "Stop still goes back: {}", cursor_s(&h));
    h.state_mut().blocked = None;
    tick(&mut h);
    assert!(!disabled(&h, PLAY_LABEL), "unblocked, it plays again");
}

/// Rests the pointer on the node labelled `label` past the tooltip's delay; whether a tooltip holds `text`.
fn tooltip_holds(h: &mut Harness<'_, State>, label: &str, text: &str) -> bool {
    let at = h.get_by_label(label).rect().center();
    h.hover_at(pos2(SIZE[0] / 2.0, SIZE[1] / 2.0));
    h.step();
    h.hover_at(at);
    h.run_steps(40);
    h.query_by_label_contains(text).is_some()
}

/// IX-23, TL-359: the play buttons' tooltips say where each stops and name every key bound to each of their actions, read
/// from the keymap: Space plays to a recording's end, Shift+Space and L all the way, Space and K pause, and a key the host
/// rebinds replaces the default there.
#[test]
fn the_play_tooltip_names_every_key_of_each_action() {
    let mut h = harness((0.0, 4.0));
    settle(&mut h);
    h.state_mut().view.set_cursor(Some(Tick(S)));
    tick(&mut h);
    let play = "Plays the recording under the playhead, or the next one, and pauses at the end of the recording.";
    assert!(tooltip_holds(&mut h, PLAY_LABEL, play), "stopped: {play}");
    assert!(h.query_by_label("Space").is_some(), "its key, in a place of its own");
    let through = "Plays on through the gaps to the end of the run. Backward: J.";
    assert!(tooltip_holds(&mut h, THROUGH_LABEL, through), "stopped: {through}");
    assert!(h.query_by_label("Shift+Space or L").is_some(), "the keys that play all the way");
    h.key_press(Key::Space);
    tick(&mut h);
    let pause = "Pauses at the playhead. Faster: L. Slower, then backward: J.";
    assert!(tooltip_holds(&mut h, PAUSE_LABEL, pause), "playing: {pause}");
    assert!(h.query_by_label("Space or K").is_some(), "the keys that pause");
    let on = "Plays on through the gaps to the end of the run.";
    assert!(tooltip_holds(&mut h, THROUGH_LABEL, on), "it stops at the recording's end: {on}");

    let mut map = eventfull_view::InputMap::default();
    map.keys
        .bind("transport.pause", vec![KeyChord::parse("P").expect("a chord")])
        .expect("a free chord");
    eventfull_timeline::input::set_input_map(&h.ctx, map);
    tick(&mut h);
    assert!(tooltip_holds(&mut h, PAUSE_LABEL, "Space or P"), "the host's key in place of K");
}

/// TL-237: Stop says where it goes back to, and while it or the loop is off, why and what turns it on.
#[test]
fn stop_and_loop_say_what_a_click_does_now() {
    let mut h = harness((0.0, 4.0));
    settle(&mut h);
    h.state_mut().view.set_cursor(Some(Tick(S)));
    tick(&mut h);
    assert!(tooltip_holds(&mut h, STOP_LABEL, "Off: nothing has played from here yet."), "before any play");
    let no_range = "Off: no stretch of time is selected. Drag over the lanes with the time range tool (Alt+1).";
    assert!(tooltip_holds(&mut h, LOOP_LABEL, no_range), "no range");
    assert!(h.query_by_label("Ctrl+L").is_some(), "its key shows while it is off too");
    h.key_press(Key::Space);
    // play starts on the frame after the key's
    for _ in 0..3 {
        tick(&mut h);
    }
    let playing = "Pauses and goes back to 0:01.000, where the last play began.";
    assert!(tooltip_holds(&mut h, STOP_LABEL, playing), "playing");
    h.key_press(Key::Space);
    tick(&mut h);
    assert_eq!(h.state().view.transport().playing(), None, "paused");
    assert!(tooltip_holds(&mut h, STOP_LABEL, "Goes back to 0:01.000, where"), "paused away from the play start");
}

/// TL-237: the transport's part of the readout bar with the readout after it: paused, playing at 2x and blocked.
#[test]
fn the_transport_bar_snapshot() {
    const ROW_PX: f32 = 28.0;
    let clock = eventfull_samples::ns_clock().expect("clock");
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(4.0)).expect("window");
    let mut view = ViewState::new(clock, window).expect("view");
    view.set_cursor(Some(Tick(S + S / 4)));
    view.select(Selection::range_only(TickSpan::new(Tick(S), Tick(2 * S)).expect("ordered")));
    let run = TickSpan::new(Tick(0), Tick(RUN_NS));
    let parts = |view: &ViewState, blocked: Option<&str>| {
        BarParts::of(view, &[], SelectTool::Range).with_transport(Some(TransportBar::of(view, run, blocked)))
    };
    let paused = parts(&view, None);
    let blocked = parts(&view, Some("no sound device"));
    view.transport_mut().play(Speed::new(2).expect("a speed"));
    let rows = [paused, parts(&view, None), blocked];
    let theme = Theme::of(eventfull_timeline::theme::Mode::Light);
    let size = vec2(640.0, ROW_PX * 3.0);
    let mut h = cpu_harness().with_size(size).build_ui(move |ui| {
        if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
            return;
        }
        let top = ui.min_rect().min;
        ui.painter().rect_filled(Rect::from_min_size(top, size), 0.0, theme.colors.surface);
        for (i, parts) in rows.iter().enumerate() {
            #[expect(clippy::cast_precision_loss, reason = "three rows")]
            let row = Rect::from_min_size(top + vec2(0.0, ROW_PX * i as f32), vec2(size.x, ROW_PX));
            let w = parts.transport_width(ui.painter(), &theme);
            let child = |ui: &mut egui::Ui, r: Rect| ui.new_child(egui::UiBuilder::new().id_salt(i).max_rect(r));
            parts.transport_ui(&mut child(ui, row.with_max_x(row.min.x + w)), &theme);
            parts.readout_ui(&mut child(ui, row.with_min_x(row.min.x + w)), &theme);
        }
    });
    h.run();
    h.snapshot_options("transport_bar", &SnapshotOptions::new().threshold(1.0).max_failed_pixels(60));
}

/// A click at `along` of the first lane's width, `held` frames of the manual clock between press and release; the
/// seconds the lane's point stood for at the release: a scrolling window moves under a held pointer.
fn click_lane(h: &mut Harness<'_, State>, along: f32, held: usize) -> f64 {
    let lane = lane(h);
    let at = pos2(lane.left() + lane.width() * along, lane.center().y);
    let press = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    h.event(egui::Event::PointerMoved(at));
    h.event(press(true));
    for _ in 0..held {
        tick(h);
    }
    h.event(press(false));
    let w = h.state().view.window();
    w.start().get() + w.span().get() * f64::from(along)
}

/// 18dec-1810: clicks on a lane while the own clock plays, with follow paging, holding the handle's place and off,
/// and after a pause: each puts the cursor under the pointer and play goes on from there, never back where it was.
#[test]
fn a_click_while_playing_moves_the_cursor_every_time() {
    for follow in [FollowStyle::Page, FollowStyle::Scroll, FollowStyle::Sweep] {
        let mut h = harness((0.0, 4.0));
        settle(&mut h);
        h.state_mut().layout.follow = follow;
        h.state_mut().view.set_cursor(Some(Tick(S / 2)));
        h.key_press(Key::Space);
        tick(&mut h);
        assert_eq!(h.state().view.transport().playing(), Some(Speed::FORWARD), "{follow:?}");
        for (k, (along, held)) in [(0.8, 1), (0.3, 0), (0.6, 3), (0.2, 1)].into_iter().enumerate() {
            tick(&mut h);
            if k == 3 {
                h.key_press(Key::Space);
                tick(&mut h);
                assert_eq!(h.state().view.transport().playing(), None, "{follow:?}: paused");
            }
            let from = cursor_s(&h);
            let at = click_lane(&mut h, along, held);
            let r = tick(&mut h);
            let after = cursor_s(&h);
            let click = r.click.unwrap_or_else(|| panic!("{follow:?} click {k}: a click on the lane"));
            assert_eq!(r.cursor_moved.map(|m| m.by), Some(CursorBy::Pointer), "{follow:?} click {k}: by the pointer");
            assert_eq!(Some(click.tick), h.state().view.cursor(), "{follow:?} click {k}: the cursor at the click");
            if follow != FollowStyle::Sweep {
                assert!(
                    (after - at).abs() < 0.01 + FRAME_S,
                    "{follow:?} click {k} at {at} s: the cursor went from {from} s to {after} s"
                );
            }
            let playing = h.state().view.transport().playing().is_some();
            for step in 0..4 {
                let before = cursor_s(&h);
                tick(&mut h);
                let now = cursor_s(&h);
                // the frame after the click takes the clock's origin there: it moves on from the next
                let want = if playing && step > 0 { before + FRAME_S } else { before };
                assert!(
                    (now - want).abs() < 1e-6,
                    "{follow:?} click {k} step {step}: {before} s to {now} s, clicked at {at} s, played at {from} s"
                );
            }
        }
    }
}

/// TL-359: Space and its button play to the end of what is recorded, Shift+Space and its button all the way: also on from
/// the first kind without a stop. Each pauses its own, the first either.
#[test]
fn space_plays_to_the_recordings_end_and_shift_space_all_the_way() {
    let mut h = harness((0.0, 4.0));
    settle(&mut h);
    h.state_mut().view.set_cursor(Some(Tick(S)));
    tick(&mut h);
    let kind = |h: &Harness<'_, State>| {
        let t = h.state().view.transport();
        (t.plays_stretch(), t.plays_through())
    };
    let (rests, to_the_end, all_the_way) = ((false, false), (true, false), (false, true));
    let space = |h: &mut Harness<'_, State>, modifiers| {
        h.key_press_modifiers(modifiers, Key::Space);
        tick(h);
    };
    space(&mut h, Modifiers::NONE);
    assert_eq!(kind(&h), to_the_end, "Space");
    space(&mut h, Modifiers::SHIFT);
    assert_eq!(kind(&h), all_the_way, "Shift+Space goes on");
    space(&mut h, Modifiers::SHIFT);
    assert_eq!(kind(&h), rests, "and pauses its own");
    space(&mut h, Modifiers::SHIFT);
    assert_eq!(kind(&h), all_the_way, "from a pause");
    space(&mut h, Modifiers::NONE);
    assert_eq!(kind(&h), rests, "Space pauses it too");
    for (label, want) in [
        (PLAY_LABEL, to_the_end),
        (THROUGH_LABEL, all_the_way),
        (THROUGH_LABEL, rests),
        (THROUGH_LABEL, all_the_way),
        (PAUSE_LABEL, rests),
        (PLAY_LABEL, to_the_end),
        (PAUSE_LABEL, rests),
    ] {
        click(&mut h, label);
        assert_eq!(kind(&h), want, "a click on {label}");
        tick(&mut h);
    }
}

/// TL-197: play with the playhead off follow's place moves the window there over the theme's glide, never in one frame,
/// and the playhead goes on all the while.
#[test]
fn follow_eases_to_its_place_when_play_starts() {
    let mut h = harness_gliding((0.0, 4.0), Duration::from_millis(300));
    settle(&mut h);
    h.state_mut().view.set_cursor(Some(Tick(3 * S)));
    h.key_press(Key::Space);
    let mut before = h.state().view.window().start().get();
    for _ in 0..30 {
        h.state().clock.step(FloatSecs::of(1.0 / 60.0));
        h.step();
        let now = h.state().view.window().start().get();
        assert!((now - before).abs() < 0.2, "no jump: from {before} s to {now} s");
        before = now;
    }
    assert!((h.state().view.window().center().get() - cursor_s(&h)).abs() < 1e-6, "at follow's place");
}
