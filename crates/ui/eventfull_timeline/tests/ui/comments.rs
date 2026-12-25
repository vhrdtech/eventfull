//! The commentary lane (MRK-5): C on a selection opens the composer and posts a thread, a click on its mark focuses it
//! and lights its anchor, the keys jump between threads and anchors, a reply goes through the thread's card, and the
//! controls that need an editor are shown disabled without one. A host's comment writer takes the posts in place of the
//! editor, with editing off. The lane's head, menu, i window, size, hide and pin are every lane's (TL-261).

use std::sync::{Arc, Mutex};

use egui::{Event, Key, Modifiers, PointerButton, Pos2, Rect, pos2, vec2};
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::{Harness, SnapshotOptions};
use eventfull_core::{Actor, ActorId, EntryRef, OnOwned, TickSpan};
use eventfull_samples::store::SampleStore;
use eventfull_time::{AxisAnchor, FloatSecs, Tick};
use eventfull_timeline::lane_view::COMMENTS_VIEW;
use eventfull_timeline::surface::{Surface, SurfaceProvider};
use eventfull_timeline::theme::Theme;
use eventfull_timeline::widget::{EditEvent, Frame, LaneId, Timeline, TimelineOptions};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::comments::{CommentError, CommentView, CommentWrite, CommentWriter, DraftOf, Written};
use eventfull_view::edit::Editor;
use eventfull_view::{LayoutOwned, ViewState, Window};

use crate::cpu_harness;

const SIZE: [f32; 2] = [1200.0, 700.0];
const RUN_NS: i64 = 2_000_000_000;
const WIDGET: Actor = Actor { id: ActorId(7), session: 1 };

struct Nobody;

impl SurfaceProvider for Nobody {
    fn begin(&mut self) {}
    fn surface(&mut self, _theme: &Theme, _s: &Surface<'_>) {}
    fn finish(&mut self) -> Option<egui::Shape> {
        None
    }
    fn moved(&mut self, _offset: egui::Vec2) -> Option<egui::Shape> {
        None
    }
}

struct State {
    sample: SampleStore,
    timeline: Option<Timeline>,
    view: ViewState,
    layout: LayoutOwned,
    editing: bool,
    /// What the host's comment writer was sent, oldest first; none while the lane posts through the editor.
    sent: Option<Sent>,
    /// Every edit event, oldest first.
    events: Vec<EditEvent>,
}

type Sent = Arc<Mutex<Vec<CommentWrite>>>;

/// A host's comment writer that keeps what it is sent, as one over another process's commands would send it on.
struct Sender(Sent);

impl CommentWriter for Sender {
    fn actor(&self) -> ActorId {
        ActorId(11)
    }

    fn write(&mut self, _store: &eventfull_store::Store, write: CommentWrite) -> Result<Written, CommentError> {
        self.0.lock().expect("not poisoned").push(write);
        Ok(Written::Sent)
    }
}

fn harness(seed: u64, editing: bool) -> Harness<'static, State> {
    build(seed, editing, None)
}

fn build(seed: u64, editing: bool, sent: Option<Sent>) -> Harness<'static, State> {
    let sample = SampleStore::new(seed).expect("sample store");
    let clock = eventfull_samples::ns_clock().expect("clock");
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(2.0)).expect("window");
    let state = State {
        sample,
        timeline: None,
        view: ViewState::new(clock, window).expect("view"),
        layout: LayoutOwned::new("comments"),
        editing,
        sent,
        events: Vec::new(),
    };
    let theme = Theme::of(eventfull_timeline::theme::Mode::Light);
    let mut h = cpu_harness().with_size(vec2(SIZE[0], SIZE[1])).with_step_dt(1.0 / 60.0).build_ui_state(
        move |ui, s: &mut State| {
            if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
                return;
            }
            let timeline = s.timeline.get_or_insert_with(|| {
                let mut t = Timeline::with_options(Arc::clone(&s.sample.store), ui.ctx(), &s.view, TimelineOptions::default());
                if s.editing {
                    t.set_editor(Some(Editor::new(WIDGET, s.view.clock().key())));
                    t.set_actor_name(WIDGET.id, "ana");
                }
                if let Some(sent) = &s.sent {
                    t.set_comment_writer(Some(Box::new(Sender(Arc::clone(sent)))));
                }
                t.set_comments(Some(CommentView::new(s.view.clock().key())));
                t
            });
            let rect = Rect::from_min_size(ui.min_rect().min, vec2(SIZE[0], SIZE[1]));
            let frame = Frame {
                title: "comments",
                clock_name: "host · 1 ns",
                markers: &[],
                run: TickSpan::new(Tick(0), Tick(RUN_NS)),
                narrow_ruler: NarrowRuler::AsSet,
            };
            let r = timeline
                .show(ui, rect, &theme, &mut s.view, &mut s.layout, &frame, Some(&mut Nobody))
                .expect("a frame");
            s.events.extend(r.edit);
        },
        state,
    );
    settle(&mut h);
    h
}

fn settle(h: &mut Harness<'_, State>) {
    // enough for a lane to slide in or out
    for _ in 0..30 {
        h.step();
        if h.state_mut().timeline.as_mut().is_some_and(|t| t.settled()) {
            h.step();
            return;
        }
    }
    panic!("the timeline did not settle");
}

fn timeline<'h>(h: &'h Harness<'_, State>) -> &'h Timeline {
    h.state().timeline.as_ref().expect("shown")
}

fn comments<'h>(h: &'h Harness<'_, State>) -> &'h CommentView {
    timeline(h).comments().expect("comments on")
}

/// The body of the frames lane on screen.
fn lane(h: &Harness<'_, State>) -> Rect {
    let frames = h.state().sample.tracks[0];
    timeline(h).lane_rect(frames).expect("frames on screen")
}

/// Presses the primary button at `from`, moves to `to`, releases there; a frame each.
fn drag(h: &mut Harness<'_, State>, from: Pos2, to: Pos2) {
    let press = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    h.event(Event::PointerMoved(from));
    h.event(press(from, true));
    h.step();
    h.event(Event::PointerMoved(to));
    h.step();
    h.event(press(to, false));
    h.step();
}

/// A click at `at`.
fn click(h: &mut Harness<'_, State>, at: Pos2) {
    drag(h, at, at);
    h.step();
}

fn key(h: &mut Harness<'_, State>, modifiers: Modifiers, k: Key) {
    h.key_press_modifiers(modifiers, k);
    h.step();
    h.step();
}

/// The pointer away from the lanes, so a key's target is the selection or the cursor.
fn away(h: &mut Harness<'_, State>) {
    h.hover_at(pos2(SIZE[0] / 2.0, SIZE[1] - 2.0));
    h.step();
}

/// The newest edit made, after it was made.
fn made(h: &Harness<'_, State>) -> EntryRef {
    match h.state().events.last() {
        Some(EditEvent::Made(at)) => *at,
        other => panic!("an edit made, got {other:?}"),
    }
}

/// Selects the frames lane from `f0` to `f1` of its length, presses C, types `text` and posts it with Ctrl+Enter: the
/// new thread's root.
fn post_on_selection(h: &mut Harness<'_, State>, (f0, f1): (f32, f32), text: &str) -> EntryRef {
    let l = lane(h);
    let x = |f: f32| l.left() + l.width() * f;
    // a drag from inside the last selection would move it (TL-295)
    h.state_mut().view.select(eventfull_view::Selection::default());
    drag(h, pos2(x(f0), l.center().y), pos2(x(f1), l.center().y));
    away(h);
    assert!(h.state().view.selection().range().is_some(), "the drag selected a range");
    key(h, Modifiers::NONE, Key::C);
    assert!(
        matches!(comments(h).draft().map(|d| &d.of), Some(DraftOf::Thread { .. })),
        "C opens the composer on a new thread"
    );
    h.event(Event::Text(text.to_owned()));
    h.step();
    key(h, Modifiers::COMMAND, Key::Enter);
    made(h)
}

/// C on a range selection opens the composer anchored on it; Ctrl+Enter posts the thread, which its mark shows over the
/// selected stretch, focused, its anchor lit on the frames lane; Ctrl+Z takes it back.
#[test]
fn c_on_a_selection_posts_a_thread_shown_on_the_lane() {
    let mut h = harness(41, true);
    let l = lane(&h);
    let root = post_on_selection(&mut h, (0.3, 0.45), "spike here");
    let c = comments(&h);
    assert!(c.draft().is_none(), "the composer closed");
    assert_eq!(c.threads().len(), 1);
    let t = &c.threads()[0];
    assert_eq!(t.root(), root);
    assert_eq!(t.thread().root.comment.text, "spike here");
    let range = h.state().view.selection().range().expect("still selected");
    assert_eq!(t.hull, Some(range), "anchored on the selection");
    let frames = h.state().sample.tracks[0];
    assert!(t.thread().anchors.iter().all(|a| a.on == OnOwned::Track(frames)), "on the selected track");
    assert_eq!(c.focused(), Some(root), "a new thread is focused");
    assert!(c.lit_on(frames).iter().any(|l| l.span == Some(range)), "its anchor lit on the frames lane");

    let mark = timeline(&h).comment_mark_rect(root).expect("drawn on the lane");
    let lane_rect = timeline(&h).comment_lane_rect().expect("the lane on screen");
    assert!(lane_rect.contains_rect(mark), "inside the lane");
    let x = |f: f32| l.left() + l.width() * f;
    assert!(
        (mark.left() - x(0.3)).abs() < 2.0 && (mark.right() - x(0.45)).abs() < 2.0,
        "over the stretch: {mark:?}"
    );
    assert!(lane_rect.bottom() <= l.top(), "the lane above the lanes");
    assert!(h.query_by_label("comment spike here").is_some(), "the mark says what it is");
    h.snapshot_options("comment_lane_focused", &SnapshotOptions::new().threshold(1.0).max_failed_pixels(60));

    key(&mut h, Modifiers::NONE, Key::Escape);
    assert_eq!(comments(&h).focused(), None, "Escape drops the focus");
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert!(comments(&h).threads().is_empty(), "the post undone");
}

/// A comment on a rectangle keeps its outline (TL-207): the outline is drawn over the stretch it was drawn on while its
/// thread is open, and not once the thread is let go; a click on the thread's mark opens it on the outline again.
#[test]
fn a_comment_on_a_rectangle_opens_on_it() {
    let mut h = harness(47, true);
    let l = lane(&h);
    let x = |f: f32| l.left() + l.width() * f;
    key(&mut h, Modifiers::ALT, Key::Num2);
    drag(&mut h, pos2(x(0.3), l.top() + l.height() * 0.2), pos2(x(0.45), l.top() + l.height() * 0.8));
    away(&mut h);
    assert!(h.state().view.selection().shape().is_some(), "the drag drew a rectangle");
    key(&mut h, Modifiers::NONE, Key::C);
    h.event(Event::Text("this burst".to_owned()));
    h.step();
    key(&mut h, Modifiers::COMMAND, Key::Enter);
    let root = comments(&h).focused().expect("the new thread is focused");
    let c = comments(&h);
    let drawings = &c.threads()[0].thread().drawings;
    assert_eq!(drawings.len(), 1, "one lane, one outline");
    let drawing = drawings[0].id;
    let outline = |h: &Harness<'_, State>| timeline(h).item_rect(drawing);
    let r = outline(&h).expect("drawn while its thread is open");
    assert!(
        (r.left() - x(0.3)).abs() < 2.0 && (r.right() - x(0.45)).abs() < 2.0,
        "over the stretch drawn: {r:?}"
    );
    h.snapshot_options("comment_on_rect", &SnapshotOptions::new().threshold(1.0).max_failed_pixels(60));
    key(&mut h, Modifiers::NONE, Key::Escape);
    assert_eq!(comments(&h).focused(), None, "Escape lets the thread go");
    assert!(outline(&h).is_none(), "the outline goes with it");
    key(&mut h, Modifiers::NONE, Key::Escape);
    assert!(h.state().view.selection().is_empty(), "a second Escape clears the selection");
    let mark = timeline(&h).comment_mark_rect(root).expect("the thread's mark");
    click(&mut h, mark.center());
    assert_eq!(comments(&h).focused(), Some(root), "the click opens the thread");
    let r = outline(&h).expect("drawn again");
    assert!((r.left() - x(0.3)).abs() < 2.0 && (r.right() - x(0.45)).abs() < 2.0, "where it was drawn: {r:?}");
}

/// A click on a thread's mark focuses it and opens its card; a second click lets go.
#[test]
fn a_click_on_a_mark_focuses_its_thread() {
    let mut h = harness(42, true);
    let root = post_on_selection(&mut h, (0.5, 0.6), "look");
    key(&mut h, Modifiers::NONE, Key::Escape);
    assert_eq!(comments(&h).focused(), None);
    assert!(h.query_by_label("Reply").is_none(), "no card without a focus");
    let mark = timeline(&h).comment_mark_rect(root).expect("drawn");
    click(&mut h, mark.center());
    assert_eq!(comments(&h).focused(), Some(root), "the click focuses");
    assert!(h.query_by_label("Reply").is_some(), "its card opens");
    click(&mut h, mark.center());
    assert_eq!(comments(&h).focused(), None, "a second click lets go");
}

/// Alt+N steps to the next thread from the cursor and brings it into view; Alt+A steps through the focused thread's
/// anchors; an anchor out of the window is counted at the lane's end, whose arrow brings it back.
#[test]
fn keys_jump_between_threads_and_anchors() {
    let mut h = harness(43, true);
    let first = post_on_selection(&mut h, (0.1, 0.15), "first");
    let second = post_on_selection(&mut h, (0.7, 0.75), "second");
    key(&mut h, Modifiers::NONE, Key::Escape);
    h.state_mut().view.set_cursor(Some(Tick(0)));
    h.step();
    key(&mut h, Modifiers::ALT, Key::N);
    assert_eq!(comments(&h).focused(), Some(first), "Alt+N: the first thread from the cursor");
    key(&mut h, Modifiers::ALT, Key::N);
    assert_eq!(comments(&h).focused(), Some(second), "and the next");
    key(&mut h, Modifiers::ALT | Modifiers::SHIFT, Key::N);
    assert_eq!(comments(&h).focused(), Some(first), "Alt+Shift+N back");

    let clock = h.state().view.clock().key();
    let late = Window::new(AxisAnchor::new(clock, Tick(0)), FloatSecs::of(1.8), FloatSecs::of(0.2)).expect("window");
    h.state_mut().view.set_window(late).expect("a window");
    h.step();
    h.step();
    let span = comments(&h).thread(first).and_then(|t| t.hull).expect("placed");
    let shown = |h: &Harness<'_, State>| {
        let visible = h.state().view.visible().expect("a window");
        visible.start() <= span.start() && span.end() <= visible.end()
    };
    assert!(!shown(&h));
    key(&mut h, Modifiers::ALT, Key::A);
    crate::glided(&mut h, |s| &s.view);
    assert!(shown(&h), "Alt+A reveals the first anchor");
    assert!(comments(&h).lit().iter().any(|l| l.hot), "and lights it alone");

    h.state_mut().view.set_window(late).expect("a window");
    h.step();
    h.step();
    let edge = "1 anchors before the window";
    assert!(h.query_by_label(edge).is_some(), "the anchor out of the window counted");
    let accent = Theme::of(eventfull_timeline::theme::Mode::Light).colors.accent;
    assert!(!crate::texts_in(&h, accent).iter().any(|t| t == "1"), "its count in the ink (TL-321)");
    h.get_by_label(edge).click();
    h.step();
    h.step();
    crate::glided(&mut h, |s| &s.view);
    assert!(shown(&h), "its arrow brings it back");
    assert!(h.query_by_label(edge).is_none(), "nothing out of the window now");
}

/// The card's Reply opens a reply composer in the card; Ctrl+Enter posts it into the thread, which the mark counts.
#[test]
fn a_reply_goes_into_the_focused_thread() {
    let mut h = harness(44, true);
    let root = post_on_selection(&mut h, (0.4, 0.5), "why");
    h.get_by_label("Reply").click();
    h.step();
    h.step();
    assert!(matches!(comments(&h).draft().map(|d| &d.of), Some(DraftOf::Reply { root: r }) if *r == root));
    assert!(h.get_by_label("Reply").accesskit_node().is_disabled(), "Reply waits while its reply is open");
    h.event(Event::Text("a dropped frame".to_owned()));
    h.step();
    key(&mut h, Modifiers::COMMAND, Key::Enter);
    let reply = made(&h);
    let t = comments(&h).thread(root).expect("the thread");
    assert_eq!(t.thread().replies.len(), 1, "one reply");
    assert_eq!(t.thread().replies[0].id, reply);
    assert_eq!(t.thread().replies[0].comment.text, "a dropped frame");
    assert!(comments(&h).draft().is_none(), "the composer closed");
    assert!(h.query_by_label("comment why").is_some());
    assert!(h.query_by_label_contains("a dropped frame").is_some(), "the card shows the reply");
}

/// Without an editor the threads are read only: C opens nothing, and the card's Reply and Resolve are disabled.
#[test]
fn without_an_editor_posting_is_disabled() {
    let mut h = harness(45, false);
    let l = lane(&h);
    drag(&mut h, pos2(l.left() + 300.0, l.center().y), pos2(l.left() + 400.0, l.center().y));
    away(&mut h);
    key(&mut h, Modifiers::NONE, Key::C);
    assert!(comments(&h).draft().is_none(), "C opens nothing without an editor");
    // a thread posted from outside, as a host's other session would
    let clock = h.state().view.clock().key();
    let mut editor = Editor::new(Actor { id: ActorId(9), session: 3 }, clock);
    let anchors = vec![eventfull_core::AnchorOwned {
        clock,
        place: eventfull_core::Place::Span(TickSpan::new(Tick(500_000_000), Tick(600_000_000)).expect("a span")),
        on: OnOwned::Time,
        run: None,
    }];
    let comment = eventfull_core::CommentOwned { text: "outside".into(), tags: Vec::new(), state: None };
    let intent = eventfull_view::EditIntent::Post { anchors, parent: None, comment };
    let root = editor
        .run(&h.state().sample.store, eventfull_view::edit::EditAction::Intent(intent))
        .expect("posted");
    h.step();
    h.step();
    let mark = timeline(&h).comment_mark_rect(root).expect("drawn");
    click(&mut h, mark.center());
    assert_eq!(comments(&h).focused(), Some(root));
    assert!(h.get_by_label("Reply").accesskit_node().is_disabled(), "Reply needs an editor");
    assert!(h.get_by_label("Resolve").accesskit_node().is_disabled(), "Resolve too");
    assert!(!h.get_by_label("Show all").accesskit_node().is_disabled(), "Show all does not");
}

/// With a host's comment writer and editing off, C opens the composer and Post sends the thread to the writer, which
/// the lane shows once the project holds it; the card's Resolve is sent the same way.
#[test]
fn a_comment_writer_takes_the_posts_with_editing_off() {
    let sent: Sent = Arc::default();
    let mut h = build(47, false, Some(Arc::clone(&sent)));
    let l = lane(&h);
    let x = |f: f32| l.left() + l.width() * f;
    drag(&mut h, pos2(x(0.2), l.center().y), pos2(x(0.3), l.center().y));
    away(&mut h);
    key(&mut h, Modifiers::NONE, Key::C);
    assert!(
        matches!(comments(&h).draft().map(|d| &d.of), Some(DraftOf::Thread { .. })),
        "C opens the composer without an editor"
    );
    h.event(Event::Text("sent on".to_owned()));
    h.step();
    key(&mut h, Modifiers::COMMAND, Key::Enter);
    assert_eq!(h.state().events.last(), Some(&EditEvent::Sent), "the post went to the writer");
    assert!(comments(&h).draft().is_none(), "the composer closed");
    assert!(comments(&h).threads().is_empty(), "nothing shows until the project holds it");
    let post = sent.lock().expect("not poisoned").pop().expect("one write");
    let CommentWrite::Post { anchors, comment, .. } = &post else {
        panic!("a new thread, got {post:?}")
    };
    let frames = h.state().sample.tracks[0];
    assert_eq!(comment.text, "sent on");
    assert!(anchors.iter().all(|a| a.on == OnOwned::Track(frames)), "on the selected track");

    // the process that writes the project makes it, as its own actor
    let clock = h.state().view.clock().key();
    let mut other = Editor::new(Actor { id: ActorId(11), session: 2 }, clock);
    let root = other.write(&h.state().sample.store, post).expect("made").made().expect("in the project");
    h.step();
    h.step();
    let mark = timeline(&h).comment_mark_rect(root).expect("drawn once the project holds it");
    click(&mut h, mark.center());
    assert!(!h.get_by_label("Reply").accesskit_node().is_disabled(), "the writer takes replies");
    h.get_by_label("Resolve").click();
    h.step();
    h.step();
    let resolve = sent.lock().expect("not poisoned").pop();
    assert_eq!(resolve, Some(CommentWrite::SetState { root, state: eventfull_core::ThreadState::Resolved }));
}

/// With time running down the lane stands beside the ruler, its marks along time and the card beside it.
#[test]
fn the_lane_stands_beside_the_ruler_when_time_runs_down() {
    let mut h = harness(46, true);
    h.state_mut().layout.arrangement.orientation = eventfull_view::Orientation::Vertical;
    settle(&mut h);
    let l = lane(&h);
    let y = |f: f32| l.top() + l.height() * f;
    drag(&mut h, pos2(l.center().x, y(0.3)), pos2(l.center().x, y(0.4)));
    away(&mut h);
    key(&mut h, Modifiers::NONE, Key::C);
    h.event(Event::Text("down here".to_owned()));
    h.step();
    key(&mut h, Modifiers::COMMAND, Key::Enter);
    let root = made(&h);
    let mark = timeline(&h).comment_mark_rect(root).expect("drawn");
    let lane_rect = timeline(&h).comment_lane_rect().expect("the lane on screen");
    assert!(lane_rect.right() <= l.left(), "beside the lanes, before them");
    assert!(lane_rect.height() > lane_rect.width(), "standing along time");
    assert!(
        (mark.top() - y(0.3)).abs() < 2.0 && (mark.bottom() - y(0.4)).abs() < 2.0,
        "over the stretch: {mark:?}"
    );
    h.snapshot_options("comment_lane_down", &SnapshotOptions::new().threshold(1.0).max_failed_pixels(60));
}

/// Discard drops the draft only on a second click: the first asks, and no post is made either way.
#[test]
fn discard_asks_before_it_drops_the_draft() {
    let mut h = harness(47, true);
    let l = lane(&h);
    let x = |f: f32| l.left() + l.width() * f;
    drag(&mut h, pos2(x(0.2), l.center().y), pos2(x(0.3), l.center().y));
    away(&mut h);
    key(&mut h, Modifiers::NONE, Key::C);
    h.event(Event::Text("half a thought".to_owned()));
    h.step();
    h.get_by_label("Discard").click();
    h.step();
    h.step();
    assert!(comments(&h).draft().is_some(), "the first click only asks");
    h.get_by_label("Drop the draft").click();
    h.step();
    h.step();
    assert!(comments(&h).draft().is_none(), "the second click drops the draft");
    assert!(comments(&h).threads().is_empty(), "nothing posted");
    assert!(h.state().events.is_empty(), "no edit made");
}

/// The comment lane's gear: a click opens its menu, the one every lane has.
fn open_menu(h: &mut Harness<'_, State>) {
    let gear = timeline(h).gear(COMMENTS_VIEW).expect("the gear on the comment lane's head");
    click(h, gear.center());
    h.step();
}

/// The comment lane is a lane like the others (TL-261): pinned above the lanes by default, one row of marks high, its
/// head a track's with the gear and the i button. The gear opens the one lane menu with the view's New comment entry
/// and every lane's settings; the i button opens its info window.
#[test]
fn the_comment_lane_has_every_lanes_head_and_menu() {
    let mut h = harness(48, true);
    let frames = lane(&h);
    let body = timeline(&h).comment_lane_rect().expect("the lane on screen");
    assert!(body.bottom() <= frames.top(), "pinned above the lanes: {body:?} {frames:?}");
    assert_eq!(body.height(), 20.0, "one row of marks, half of the old two rows");
    let head = timeline(&h).view_head_rect(COMMENTS_VIEW).expect("its head");
    let (gear, info) = (timeline(&h).gear(COMMENTS_VIEW), timeline(&h).info_button(COMMENTS_VIEW));
    assert!(gear.is_some_and(|g| head.contains_rect(g)), "the gear on its head");
    assert!(info.is_some_and(|i| head.contains_rect(i)), "the i button on its head");
    assert!(h.query_by_label("Comments 0").is_none(), "no head of its own");
    h.snapshot_options("comment_lane_pinned", &SnapshotOptions::new().threshold(1.0).max_failed_pixels(60));

    open_menu(&mut h);
    for entry in ["New comment", "Pinned", "Hide lane", "Rows before folding"] {
        assert!(h.query_by_label(entry).is_some(), "the menu has {entry}");
    }
    h.key_press(Key::Escape);
    h.step();

    click(&mut h, info.expect("drawn").center());
    assert_eq!(timeline(&h).info_open(), [LaneId::from(COMMENTS_VIEW)], "the i button opens its window");
    h.step();
    assert!(h.query_by_label_contains("A view lane: eventfull.comments").is_some(), "the window names the view");
}

/// Unpinned from its menu, the comment lane stands among the lanes and the layout keeps it there; Hide lane leaves it
/// out until the show command brings it back.
#[test]
fn the_comment_lane_unpins_and_hides_from_its_menu() {
    let mut h = harness(49, true);
    open_menu(&mut h);
    h.get_by_label("Pinned").click();
    h.step();
    assert_eq!(
        h.state().layout.view(COMMENTS_VIEW).and_then(|d| d.pinned),
        Some(false),
        "the layout keeps it unpinned"
    );
    h.key_press(Key::Escape);
    settle(&mut h);
    let head = timeline(&h).view_head_rect(COMMENTS_VIEW).expect("still shown");
    let frames = timeline(&h).head_rect(h.state().sample.tracks[0]).expect("frames' head");
    assert!(head.left() == frames.left() && head.width() == frames.width(), "a head among the lanes'");
    h.snapshot_options("comment_lane_unpinned", &SnapshotOptions::new().threshold(1.0).max_failed_pixels(60));

    open_menu(&mut h);
    h.get_by_label("Hide lane").click();
    // the frame that hides it, then its slide out
    h.step();
    settle(&mut h);
    assert!(h.state().layout.view(COMMENTS_VIEW).is_some_and(|d| d.hidden), "the layout keeps it hidden");
    assert!(timeline(&h).view_head_rect(COMMENTS_VIEW).is_none(), "left out of the lanes");
}

/// The lane sized larger on its edge shows more rows: two overlapping threads, one count mark in the default row,
/// each in its own row once the lane is three rows high.
#[test]
fn the_comment_lane_sized_larger_shows_more_rows() {
    let mut h = harness(50, true);
    let a = post_on_selection(&mut h, (0.2, 0.5), "first");
    let b = post_on_selection(&mut h, (0.3, 0.6), "second");
    away(&mut h);
    let mark = |h: &Harness<'_, State>, r| timeline(h).comment_mark_rect(r).expect("drawn");
    assert_eq!(mark(&h, a), mark(&h, b), "one row: the two share a count mark");
    let head = timeline(&h).view_head_rect(COMMENTS_VIEW).expect("its head");
    drag(&mut h, pos2(head.center().x, head.bottom()), pos2(head.center().x, head.bottom() + 40.0));
    settle(&mut h);
    let kept = h
        .state()
        .layout
        .view(COMMENTS_VIEW)
        .and_then(|d| d.size_px(eventfull_view::Orientation::Horizontal));
    assert_eq!(kept, Some(60), "the size kept under the view's id");
    away(&mut h);
    assert!(mark(&h, a).top() < mark(&h, b).top(), "each thread in its own row");
    h.snapshot_options("comment_lane_resized", &SnapshotOptions::new().threshold(1.0).max_failed_pixels(60));
}

/// Whether the lane's row at its vertical centre, near its left edge, draws anything over its background: where the
/// empty-lane hint is drawn.
fn empty_lane_hint_drawn(h: &mut Harness<'_, State>) -> bool {
    let l = timeline(h).comment_lane_rect().expect("the lane on screen");
    let image = h.render().expect("a render");
    let ppp = h.ctx.pixels_per_point();
    let px = |v: f32| (v * ppp).round() as u32;
    let y = px(l.center().y);
    let right = px(l.right() - 4.0).min(image.width() - 1);
    let bg = image.get_pixel(right, y).0;
    let x1 = px(l.left() + 280.0).min(image.width() - 1);
    (px(l.left() + 2.0)..x1).any(|x| image.get_pixel(x, y).0 != bg)
}

/// An empty lane hints that a selection and C post a comment, when something takes it (TL-261 regression: the hint
/// was dropped when the lane moved to the lanes' shared head and menu).
#[test]
fn an_empty_lane_hints_at_the_composer() {
    let mut h = harness(51, true);
    assert!(comments(&h).threads().is_empty(), "nothing posted");
    assert!(empty_lane_hint_drawn(&mut h), "the hint drawn over the empty lane");
    h.snapshot_options("comment_lane_empty", &SnapshotOptions::new().threshold(1.0).max_failed_pixels(60));
}

/// Without an editor or a writer the empty lane still hints that it holds nothing, with no mention of C.
#[test]
fn an_empty_lane_without_posting_still_hints() {
    let mut h = harness(52, false);
    assert!(comments(&h).threads().is_empty(), "nothing posted");
    assert!(empty_lane_hint_drawn(&mut h), "the hint drawn over the empty lane");
    h.snapshot_options("comment_lane_empty_no_editor", &SnapshotOptions::new().threshold(1.0).max_failed_pixels(60));
}

/// A thread's card shows the host's part of it under the posts, and none once the host takes it back.
#[test]
fn the_hosts_part_shows_in_a_threads_card() {
    let mut h = harness(48, true);
    let root = post_on_selection(&mut h, (0.5, 0.6), "look");
    let asked: Arc<Mutex<Vec<EntryRef>>> = Arc::default();
    let kept = Arc::clone(&asked);
    let part = move |ui: &mut egui::Ui, of: EntryRef| {
        kept.lock().expect("not poisoned").push(of);
        ui.label("the host's part");
    };
    h.state_mut().timeline.as_mut().expect("shown").set_thread_part(Some(Box::new(part)));
    h.step();
    h.step();
    let (text, part) = (h.get_by_label("look").rect(), h.get_by_label("the host's part").rect());
    assert!(text.bottom() <= part.top(), "under the posts");
    assert!(asked.lock().expect("not poisoned").iter().all(|of| *of == root), "for the open thread");
    h.state_mut().timeline.as_mut().expect("shown").set_thread_part(None);
    h.step();
    h.step();
    assert!(h.query_by_label("the host's part").is_none());
}
