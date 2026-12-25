//! A timeline taken to another window (TL-362): a window has an egui context, a thread and a clock of its own. What
//! belongs to the old context is made again, what a person did stays, and two windows leave each other's lead alone.

use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use egui::{Context, Key, Modifiers};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use eventfull_core::{Actor, ActorId};
use eventfull_samples::store::SampleStore;
use eventfull_store::LaneTrack;
use eventfull_time::{Tick, TickSpan};
use eventfull_timeline::widget::Timeline;
use eventfull_view::edit::Editor;
use eventfull_view::inspect::section::Section;
use eventfull_view::{Selection, ViewContext};

use crate::info::read;
use crate::inspector::inspect;
use crate::pinned::{pin_packet, pinned, video};
use crate::widget::{State, harness, harness_of, settle, state, state_of, until};

/// The harness draws this many frames a second of its time.
const FRAMES_PER_S: usize = 60;
/// How long a wake from another thread is waited for before the test fails.
const WAKE_MAX: Duration = Duration::from_secs(30);

fn timeline<'a>(h: &'a Harness<'_, State>) -> &'a Timeline {
    h.state().timeline.as_ref().expect("timeline")
}

/// What `h` showed, in a window of its own; `h` is left with another store.
fn moved(h: &mut Harness<'_, State>) -> Harness<'static, State> {
    into_window(std::mem::replace(h.state_mut(), state(1)))
}

/// A new window that shows `state`, its timeline told that it moved there.
fn into_window(mut state: State) -> Harness<'static, State> {
    let mut timeline = state.timeline.take().expect("timeline");
    // the harness draws a first frame as it is made, before the timeline can be told its context
    let mut h = harness_of(state);
    timeline.moved(&h.ctx);
    h.state_mut().timeline = Some(timeline);
    h
}

/// Hears each repaint asked of `ctx` from now on.
fn wakes(ctx: &Context) -> Receiver<()> {
    let (tell, told) = channel();
    // a context may outlive the test's interest in it
    ctx.set_request_repaint_callback(move |_| tell.send(()).unwrap_or_default());
    told
}

/// Taken to a window on another thread, the lanes draw the same pixels, a heat map's from a texture uploaded there.
#[test]
fn a_moved_timeline_draws_the_same_on_another_thread() {
    let mut h = harness_of(state_of(SampleStore::with_spectrogram(3).expect("sample store")));
    settle(&mut h, 8);
    let before = h.render().expect("render with wgpu (software renderer is fine)");
    let uploads = timeline(&h).kept().uploads();
    assert!(uploads > 0, "the heat map has a texture");
    let shown = std::mem::replace(h.state_mut(), state(1));
    let (after, again) = std::thread::spawn(move || {
        let mut h = into_window(shown);
        settle(&mut h, 8);
        let after = h.render().expect("render with wgpu (software renderer is fine)");
        (after, timeline(&h).kept().uploads())
    })
    .join()
    .expect("the other window's thread");
    assert_eq!(again, uploads + 1, "the texture is made once in the new context");
    assert!(before == after, "the same pixels");
}

/// The selection, a hidden lane, a pinned card, an open info window and an open inspector stay, each drawn again.
#[test]
fn what_a_person_opened_stays() {
    let (mut h, video) = video();
    pin_packet(&mut h, video, 5, 1);
    inspect(&mut h, video, Section::Time);
    h.state_mut().timeline.as_mut().expect("timeline").toggle_info(video);
    read(&mut h, video);
    let other = h.state().sample.tracks[0];
    h.state_mut().layout.lane_mut(other).hidden = true;
    let selected = Selection::range_on(TickSpan::new(Tick(100), Tick(200)).expect("ordered"), [video]);
    h.state_mut().view.select(selected.clone());
    settle(&mut h, 8);

    let mut h = moved(&mut h);
    settle(&mut h, 8);
    read(&mut h, video);
    until(
        &mut h,
        "the pinned card",
        |s| matches!(pinned(s).as_slice(), [p] if p.first == 5 && p.rect.is_some()),
    );
    let t = timeline(&h);
    assert_eq!(t.inspected().collect::<Vec<_>>(), [(LaneTrack::of(video), Section::Time)]);
    assert!(t.inspector_rect(LaneTrack::of(video)).is_some(), "the inspector is drawn");
    assert!(t.head_rect(other).is_none(), "the lane stays hidden");
    assert_eq!(h.state().view.selection(), &selected);
}

/// A marker made in the old window is undone in the new one.
#[test]
fn an_edit_is_undone_after_the_move() {
    let mut h = harness(3);
    settle(&mut h, 8);
    let clock = h.state().view.clock().key();
    let actor = Actor { id: ActorId(7), session: 1 };
    h.state_mut().timeline.as_mut().expect("timeline").set_editor(Some(Editor::new(actor, clock)));
    h.state_mut().view.set_cursor(Some(Tick(500_000_000)));
    h.run_steps(2);
    h.key_press(Key::M);
    h.run_steps(2);
    let editor = |h: &Harness<'_, State>| timeline(h).editor().cloned().expect("an editor");
    let marker = editor(&h).selected().expect("the marker made is selected");
    // its name opens in place; left empty
    h.key_press(Key::Enter);
    h.run_steps(2);
    assert!(editor(&h).item(marker).is_some(), "made");

    let mut h = moved(&mut h);
    settle(&mut h, 8);
    assert!(editor(&h).item(marker).is_some(), "still there");
    h.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    h.run_steps(3);
    assert!(editor(&h).item(marker).is_none(), "undone");
}

/// A change of the store wakes the window the timeline is in, not the one it left.
#[test]
fn a_change_wakes_the_new_window_alone() {
    let mut old = harness(2);
    settle(&mut old, 8);
    let mut live = old.state().sample.live("bus.live").expect("live run");
    until(&mut old, "the live track", |s| {
        s.timeline.as_ref().is_some_and(|t| t.head_rect(live.track).is_some())
    });
    settle(&mut old, 8);
    let mut new = moved(&mut old);
    settle(&mut new, 8);
    new.run_steps(FRAMES_PER_S);
    let (at_old, at_new) = (wakes(&old.ctx), wakes(&new.ctx));
    live.push(10).expect("push");
    at_new.recv_timeout(WAKE_MAX).expect("the new window is woken");
    assert!(at_old.try_recv().is_err(), "the old one is left alone");
}

/// The new context counts its time from zero: the notice of a hidden lane has its own few seconds there, not the old
/// window's hours, and the card under the pointer opens as before.
#[test]
fn times_of_the_old_window_do_not_hold_the_new_one() {
    let mut h = harness(3);
    settle(&mut h, 8);
    h.run_steps(5 * FRAMES_PER_S);
    let frames = h.state().sample.tracks[0];
    h.state_mut().layout.lane_mut(frames).hidden = true;
    settle(&mut h, 8);
    h.run_steps(3);
    let notice = "can0.frames is hidden.";
    assert!(h.query_by_label(notice).is_some(), "the notice names it");

    let mut h = moved(&mut h);
    settle(&mut h, 8);
    assert!(h.query_by_label(notice).is_some(), "it goes along");
    h.run_steps(7 * FRAMES_PER_S);
    assert!(h.query_by_label(notice).is_none(), "its time is over");
    let phase = h.state().sample.tracks[2];
    let at = timeline(&h).lane_rect(phase).expect("on screen").center();
    h.hover_at(at);
    until(&mut h, "the card", |s| s.timeline.as_ref().and_then(Timeline::hover_popup).is_some());
}

/// Two windows over one view context, each view in a place of its own: the lead stays with the window used last, so
/// neither window redraws the other without end.
#[test]
fn two_windows_do_not_take_the_lead_from_each_other() {
    let context = ViewContext::new(eventfull_samples::ns_clock().expect("clock").key());
    let window = |focused: bool| {
        let mut st = state(3);
        st.view.set_own_place(true);
        st.view.link(&context).expect("linked");
        let mut h = harness_of(st);
        h.input_mut().focused = focused;
        settle(&mut h, 8);
        h
    };
    let (mut a, mut b) = (window(true), window(false));
    let leads = |h: &Harness<'_, State>| h.state().view.leads();
    a.run_steps(2);
    b.run_steps(2);
    assert!(leads(&a) && !leads(&b), "the window with the focus leads");
    let version = context.version();
    for _ in 0..5 {
        a.step();
        b.step();
    }
    assert_eq!(context.version(), version, "still windows change nothing");

    a.input_mut().focused = false;
    b.input_mut().focused = true;
    b.run_steps(2);
    a.run_steps(2);
    b.run_steps(2);
    assert!(leads(&b) && !leads(&a), "the lead follows the focus");
}
