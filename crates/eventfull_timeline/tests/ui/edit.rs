//! Editing on the timeline (API-5, MRK-1, TL-25): each edit made by keys and drags and undone, a drawing, a snap to an
//! item edge, a conflict picked in its card, a delete reverted, and an agent's op shown in the running view.

use std::sync::Arc;
use std::time::Duration;

use egui::{Key, Modifiers, PointerButton, Pos2, Rect, Vec2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use eventfull_core::{
    Actor, ActorId, AnchorOwned, CallOwned, DeleteItem, EntryRef, MarkerKind, MarkerOwned, Place, ShapeOwned, TickSpan, UserItemOwned,
};
use eventfull_samples::store::SampleStore;
use eventfull_time::{AxisAnchor, Tick};
use eventfull_timeline::surface::{Surface, SurfaceProvider};
use eventfull_timeline::theme::Theme;
use eventfull_timeline::widget::{EditEvent, Frame, Timeline, TimelineOptions};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::edit::{Editor, UserPayload};
use eventfull_view::{LayoutOwned, ViewState, Window};

use crate::cpu_harness;

const SETTLE: Duration = Duration::from_secs(30);
const SIZE: [f32; 2] = [1200.0, 700.0];
const RUN_NS: i64 = 2_000_000_000;
const WIDGET: Actor = Actor { id: ActorId(7), session: 1 };
const AGENT: Actor = Actor { id: ActorId(8), session: 2 };

struct Nobody;

impl SurfaceProvider for Nobody {
    fn begin(&mut self) {}
    fn surface(&mut self, _theme: &Theme, _s: &Surface<'_>) {}
    fn finish(&mut self) -> Option<egui::Shape> {
        None
    }
}

struct State {
    sample: SampleStore,
    timeline: Option<Timeline>,
    view: ViewState,
    layout: LayoutOwned,
    /// Every edit event, oldest first.
    events: Vec<EditEvent>,
}

fn harness(seed: u64) -> Harness<'static, State> {
    let sample = SampleStore::new(seed).expect("sample store");
    let clock = eventfull_samples::ns_clock().expect("clock");
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), 0.0, 2.0).expect("window");
    let state = State {
        sample,
        timeline: None,
        view: ViewState::new(clock, window).expect("view"),
        layout: LayoutOwned::new("edit"),
        events: Vec::new(),
    };
    let theme = Theme::of(eventfull_timeline::theme::Mode::Light);
    let mut h = cpu_harness().with_size(vec2(SIZE[0], SIZE[1])).with_step_dt(1.0 / 60.0).build_ui_state(
        move |ui, s: &mut State| {
            if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
                return;
            }
            let timeline = s.timeline.get_or_insert_with(|| {
                let mut t =
                    Timeline::with_options(Arc::clone(&s.sample.store), ui.ctx(), &s.view, TimelineOptions::default()).expect("timeline");
                t.set_editor(Some(Editor::new(WIDGET, s.view.clock().key())));
                t.set_actor_name(AGENT.id, "agent");
                t
            });
            let rect = Rect::from_min_size(ui.min_rect().min, vec2(SIZE[0], SIZE[1]));
            let frame = Frame {
                title: "edit",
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
    for _ in 0..8 {
        h.step();
        if h.state_mut().timeline.as_mut().is_some_and(|t| t.settle(SETTLE)) {
            h.step();
            return;
        }
    }
    panic!("the timeline did not settle");
}

fn timeline<'h>(h: &'h Harness<'_, State>) -> &'h Timeline {
    h.state().timeline.as_ref().expect("shown")
}

fn editor<'h>(h: &'h Harness<'_, State>) -> &'h Editor {
    timeline(h).editor().expect("editing")
}

/// The body of the frames lane on screen.
fn lane(h: &Harness<'_, State>) -> Rect {
    let frames = h.state().sample.tracks[0];
    timeline(h).lane_rect(frames).expect("frames on screen")
}

/// The newest edit made, after it was made.
fn made(h: &Harness<'_, State>) -> EntryRef {
    match h.state().events.last() {
        Some(EditEvent::Made(at)) => *at,
        other => panic!("an edit made, got {other:?}"),
    }
}

fn place(h: &Harness<'_, State>, id: EntryRef) -> Option<Place> {
    editor(h).item(id).and_then(|i| i.item.anchor().map(|a| a.place))
}

fn text(h: &Harness<'_, State>, id: EntryRef) -> Option<String> {
    editor(h).item(id).and_then(|i| i.payload.text().map(str::to_owned))
}

/// A click at `at`, a frame for each step.
fn click(h: &mut Harness<'_, State>, at: Pos2) {
    drag(h, at, Vec2::ZERO, Modifiers::NONE);
}

/// Presses the primary button at `at` with `modifiers`, moves by `by` in two steps, releases it.
fn drag(h: &mut Harness<'_, State>, at: Pos2, by: Vec2, modifiers: Modifiers) {
    let press = |pos, pressed| egui::Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers };
    h.event(egui::Event::ModifiersChanged(modifiers));
    h.event(egui::Event::PointerMoved(at));
    h.event(press(at, true));
    h.step();
    h.event(egui::Event::PointerMoved(at + by * 0.5));
    h.step();
    h.event(egui::Event::PointerMoved(at + by));
    h.step();
    h.event(press(at + by, false));
    h.step();
    h.event(egui::Event::ModifiersChanged(Modifiers::NONE));
    h.step();
}

fn key(h: &mut Harness<'_, State>, modifiers: Modifiers, k: Key) {
    h.key_press_modifiers(modifiers, k);
    h.step();
    h.step();
}

/// Types `text` into the name field open in place and puts it with Enter.
fn name(h: &mut Harness<'_, State>, text: &str) {
    h.event(egui::Event::Text(text.to_owned()));
    h.step();
    key(h, Modifiers::NONE, Key::Enter);
}

/// The tick a click at `x` on the frames lane puts the cursor on; the pointer then leaves the lanes, so a key's edit
/// lands on the cursor, not on an item under it.
fn cursor_at(h: &mut Harness<'_, State>, x: f32) -> Tick {
    let l = lane(h);
    click(h, egui::pos2(x, l.center().y));
    h.hover_at(egui::pos2(SIZE[0] / 2.0, SIZE[1] - 2.0));
    h.step();
    h.state().view.cursor().expect("a click puts the cursor")
}

/// M drops a marker at the cursor and opens its name in place; the name is put, the marker dragged and each step
/// undone and redone with the edit keys.
#[test]
fn a_marker_named_moved_deleted_and_each_undone() {
    let mut h = harness(21);
    let l = lane(&h);
    let at = cursor_at(&mut h, l.left() + 300.0);
    key(&mut h, Modifiers::NONE, Key::M);
    let id = made(&h);
    assert_eq!(place(&h, id), Some(Place::At(at)), "at the cursor");
    assert_eq!(editor(&h).renaming().map(|(i, _)| i), Some(id), "its name opens in place");
    name(&mut h, "clap");
    assert_eq!(text(&h, id).as_deref(), Some("clap"));
    assert!(editor(&h).renaming().is_none());

    let r = timeline(&h).item_rect(id).expect("drawn");
    drag(&mut h, egui::pos2(r.center().x, l.center().y), vec2(150.0, 0.0), Modifiers::NONE);
    let Some(Place::At(moved)) = place(&h, id) else {
        panic!("a tick item")
    };
    assert!(moved > at, "moved later: {moved:?} after {at:?}");
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(place(&h, id), Some(Place::At(at)), "the move undone");
    key(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::Z);
    assert_eq!(place(&h, id), Some(Place::At(moved)), "the move redone");

    assert_eq!(editor(&h).selected(), Some(id));
    key(&mut h, Modifiers::NONE, Key::Delete);
    assert_eq!(place(&h, id), None, "deleted");
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(place(&h, id), Some(Place::At(moved)), "the delete undone");
    key(&mut h, Modifiers::COMMAND, Key::Z);
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(text(&h, id).as_deref(), Some(""), "the name undone");
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(place(&h, id), None, "the marker undone");
    let entry = h.state().sample.store.project().actor_of(id);
    assert_eq!(entry, Some(WIDGET.id), "made under the widget's actor");
}

/// Alt-drag drags out a span; its end handle resizes it; flags and grades drop at the cursor; each is undone.
#[test]
fn a_span_resized_a_flag_and_a_grade() {
    let mut h = harness(22);
    let l = lane(&h);
    drag(&mut h, egui::pos2(l.left() + 200.0, l.center().y), vec2(200.0, 0.0), Modifiers::ALT);
    let id = made(&h);
    let Some(Place::Span(span)) = place(&h, id) else { panic!("a span") };
    key(&mut h, Modifiers::NONE, Key::Escape);
    let r = timeline(&h).item_rect(id).expect("drawn");
    drag(&mut h, egui::pos2(r.right() - 1.0, l.center().y), vec2(100.0, 0.0), Modifiers::NONE);
    let Some(Place::Span(longer)) = place(&h, id) else {
        panic!("a span")
    };
    assert_eq!(longer.start(), span.start(), "the start stays");
    assert!(longer.end() > span.end(), "the end moved: {longer:?} from {span:?}");
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(place(&h, id), Some(Place::Span(span)), "the resize undone");

    let at = cursor_at(&mut h, l.left() + 600.0);
    key(&mut h, Modifiers::NONE, Key::F);
    let flag = made(&h);
    key(&mut h, Modifiers::NONE, Key::Escape);
    assert!(editor(&h).item(flag).expect("there").payload.is_flag());
    assert_eq!(place(&h, flag), Some(Place::At(at)));
    key(&mut h, Modifiers::NONE, Key::G);
    let grade = made(&h);
    assert!(matches!(&editor(&h).item(grade).expect("there").payload, UserPayload::Grade(g) if g.score == 1));
    key(&mut h, Modifiers::NONE, Key::G);
    assert!(
        matches!(&editor(&h).item(grade).expect("there").payload, UserPayload::Grade(g) if g.score == 2),
        "the selected grade steps"
    );
    key(&mut h, Modifiers::COMMAND, Key::Z);
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(place(&h, grade), None, "both grade steps undone");

    let frames = h.state().sample.tracks[0];
    let Some(eventfull_timeline::surface::Body::Events(body)) = timeline(&h).body(frames) else {
        panic!("an event lane")
    };
    let mark = body.marks.last().expect("a mark").clone();
    h.hover_at(egui::pos2(l.left() + (mark.along0 + mark.along1) as f32 / 2.0, l.center().y));
    until(&mut h, "the hovered item read", |t| t.hovered().is_some_and(|(_, _, items)| !items.is_empty()));
    key(&mut h, Modifiers::NONE, Key::F);
    let on_item = editor(&h).item(made(&h)).expect("there").item.anchor().expect("anchored").clone();
    assert_eq!(on_item.on.track(), Some(frames), "a flag lands on the hovered item (MRK-1)");
    let ordinal = on_item.on.item().map(|i| i.ordinal).expect("on the exact item");
    assert!(mark.ordinals.contains(&ordinal), "one of the mark's items: {ordinal} in {:?}", mark.ordinals);
}

/// Steps until `done` holds of the timeline, waiting for the worker between frames.
fn until(h: &mut Harness<'_, State>, what: &str, done: impl Fn(&Timeline) -> bool) {
    for _ in 0..100 {
        h.step();
        if done(timeline(h)) {
            return;
        }
        timeline(h).wait(SETTLE);
    }
    panic!("{what}: not after 100 frames");
}

/// D draws a stroke along a drag on the lane; R a rectangle; each a drawing anchored to the span it covers.
#[test]
fn a_drawing_on_a_row() {
    let mut h = harness(23);
    let l = lane(&h);
    let frames = h.state().sample.tracks[0];
    key(&mut h, Modifiers::NONE, Key::D);
    drag(&mut h, egui::pos2(l.left() + 100.0, l.top() + 2.0), vec2(300.0, l.height() - 4.0), Modifiers::NONE);
    let id = made(&h);
    let shown = editor(&h).item(id).expect("drawn").clone();
    assert_eq!(shown.item.anchor().and_then(|a| a.on.track()), Some(frames), "on the row drawn on");
    let UserPayload::Drawing(d) = &shown.payload else {
        panic!("a drawing: {:?}", shown.payload)
    };
    let ShapeOwned::Stroke(points) = &d.shape else { panic!("a stroke") };
    assert!(points.len() >= 3, "every step of the drag: {points:?}");
    let (first, last) = (points[0].fractions(), points[points.len() - 1].fractions());
    assert!(first.0 < 0.01 && first.1 < 0.2 && last.0 > 0.99 && last.1 > 0.8, "{first:?} to {last:?}");
    assert!(timeline(&h).item_rect(id).is_some(), "shown");
    assert_eq!(editor(&h).tool(), None, "a tool draws once");

    key(&mut h, Modifiers::NONE, Key::R);
    drag(&mut h, egui::pos2(l.left() + 500.0, l.top() + 4.0), vec2(80.0, 10.0), Modifiers::NONE);
    let rect = made(&h);
    assert!(
        matches!(&editor(&h).item(rect).expect("drawn").payload, UserPayload::Drawing(d) if matches!(d.shape, ShapeOwned::Rect { .. }))
    );
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(place(&h, rect), None, "the rectangle undone");
}

/// A marker dragged near an event's edge lands on it.
#[test]
fn a_drag_snaps_to_an_item_edge() {
    let mut h = harness(24);
    let l = lane(&h);
    let frames = h.state().sample.tracks[0];
    let Some(eventfull_timeline::surface::Body::Events(body)) = timeline(&h).body(frames) else {
        panic!("an event lane")
    };
    let body = body.clone();
    let mark = body.marks.iter().find(|m| m.along0 > 400.0 && m.along0 < 900.0).expect("a mark mid-lane").clone();
    let _ = cursor_at(&mut h, l.left() + 100.0);
    key(&mut h, Modifiers::NONE, Key::M);
    let id = made(&h);
    key(&mut h, Modifiers::NONE, Key::Escape);
    let r = timeline(&h).item_rect(id).expect("drawn");
    let to = l.left() + mark.along0 as f32 + 3.0;
    drag(&mut h, egui::pos2(r.center().x, l.center().y), vec2(to - r.center().x, 0.0), Modifiers::NONE);
    let edges: Vec<Tick> = body.marks.iter().flat_map(|m| [m.start, m.end]).collect();
    let Some(Place::At(t)) = place(&h, id) else { panic!("a tick item") };
    assert!(edges.contains(&t), "snapped to an item's edge: {t:?} near {:?}", mark.start);
}

/// A rename that meets the agent's rename shows a card with both names; picking mine puts it.
#[test]
fn a_conflict_picked_in_its_card() {
    let mut h = harness(25);
    let l = lane(&h);
    let _ = cursor_at(&mut h, l.left() + 300.0);
    key(&mut h, Modifiers::NONE, Key::M);
    let id = made(&h);
    name(&mut h, "first");
    key(&mut h, Modifiers::NONE, Key::F2);
    let theirs = renamed(&h, id, "theirs");
    h.state().sample.store.call_as(AGENT, CallOwned::PutItem(theirs)).expect("the agent renames it");
    name(&mut h, "mine");
    assert_eq!(h.state().events.last(), Some(&EditEvent::Conflict));
    h.get_by_label("changed by agent since you read it");
    h.get_by_label("Keep theirs: \u{201c}theirs\u{201d}");
    h.get_by_label("Keep mine: \u{201c}mine\u{201d}").click();
    h.step();
    h.step();
    assert_eq!(text(&h, id).as_deref(), Some("mine"), "mine put over theirs");
    assert!(editor(&h).conflicts().is_empty(), "the card goes");
}

/// A drag of a marker the agent deletes meanwhile shows "deleted by agent"; Revert brings it back, moved.
#[test]
fn a_delete_reverted_from_its_card() {
    let mut h = harness(26);
    let l = lane(&h);
    let at = cursor_at(&mut h, l.left() + 300.0);
    key(&mut h, Modifiers::NONE, Key::F);
    let id = made(&h);
    key(&mut h, Modifiers::NONE, Key::Escape);
    let r = timeline(&h).item_rect(id).expect("drawn");
    let start = egui::pos2(r.center().x, l.center().y);
    let press = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    h.event(egui::Event::PointerMoved(start));
    h.event(press(start, true));
    h.step();
    h.event(egui::Event::PointerMoved(start + vec2(60.0, 0.0)));
    h.step();
    h.state()
        .sample
        .store
        .call_as(AGENT, CallOwned::DeleteItem(DeleteItem { id }))
        .expect("the agent deletes it");
    h.event(egui::Event::PointerMoved(start + vec2(120.0, 0.0)));
    h.step();
    h.event(press(start + vec2(120.0, 0.0), false));
    h.step();
    h.step();
    assert_eq!(h.state().events.last(), Some(&EditEvent::Conflict));
    h.get_by_label("deleted by agent");
    h.get_by_label("Revert").click();
    h.step();
    h.step();
    let Some(Place::At(back)) = place(&h, id) else { panic!("back") };
    assert!(back > at, "back where it was dragged: {back:?} after {at:?}");
}

/// An agent's marker, made through the store while the view runs, shows in it.
#[test]
fn an_agents_op_shows_in_a_running_view() {
    let mut h = harness(27);
    let store = Arc::clone(&h.state().sample.store);
    let clock = h.state().view.clock().key();
    let marker = MarkerOwned {
        name: "agent's".into(),
        colour: None,
        note: String::new(),
        kind: MarkerKind::Issue,
    };
    let anchor = AnchorOwned {
        clock,
        place: Place::At(Tick(RUN_NS / 2)),
        on: eventfull_core::OnOwned::Time,
    };
    let id = store
        .call_made_as(AGENT, |_, next| {
            let payload = eventfull_view::typed("Marker", &marker)?;
            Ok::<_, eventfull_view::IntentError>(CallOwned::PutItem(UserItemOwned {
                id: next,
                anchors: vec![anchor],
                parent: None,
                payload,
                based_on: None,
            }))
        })
        .expect("the agent's marker");
    h.step();
    let r = timeline(&h).item_rect(id).expect("shown in the running view");
    assert!(lane(&h).x_range().contains(r.center().x));
    h.get_by_label("marker agent's");
}

fn renamed(h: &Harness<'_, State>, id: EntryRef, name: &str) -> UserItemOwned {
    let s = editor(h).item(id).expect("there");
    let payload = s.payload.with_text(name).expect("a marker").to_typed().expect("encodes").expect("typed");
    UserItemOwned { payload, ..s.item.clone() }
}
