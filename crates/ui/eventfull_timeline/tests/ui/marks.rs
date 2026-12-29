//! The timeline's marks (TL-381): a frame's input before its span, the layout and the lanes inside it, at no
//! allocation of a warm frame's.

use egui::{Event, Modifiers, MouseWheelUnit, PointerButton, Pos2, TouchPhase, pos2, vec2};
use egui_kittest::Harness;
use logweaver_marks::fakes::{Collect, Kept, Owned};
use logweaver_marks::{Drain, Filter, Level, set_filter};

use crate::widget::{State, harness, settle};

/// Over the lanes, clear of the heads and the ruler.
const AT: Pos2 = pos2(700.0, 300.0);

fn drained() -> Collect {
    let mut sink = Collect::default();
    Drain::new().drain(&mut sink);
    sink
}

fn name(m: &Kept) -> &'static str {
    logweaver_marks::callsite(m.callsite).expect("a mark's callsite is registered").name()
}

fn named<'a>(sink: &'a Collect, what: &'a str) -> impl Iterator<Item = &'a Kept> {
    sink.marks.iter().filter(move |m| name(m) == what)
}

/// The kind of an input event's mark.
fn kind(m: &Kept) -> &str {
    match m.args.as_slice() {
        [(0, Owned::Str(kind))] => kind,
        other => panic!("an input mark holds its kind alone: {other:?}"),
    }
}

/// Whether `m` lies inside `span` on its thread, deeper than it.
fn is_inside(m: &Kept, span: &Kept) -> bool {
    m.id.thread == span.id.thread && m.depth > span.depth && span.start <= m.start && m.end <= span.end
}

fn wheel(h: &Harness<'_, State>, along: f32) {
    h.event(Event::MouseWheel {
        source: egui::MouseWheelSource::Unknown,
        unit: MouseWheelUnit::Point,
        delta: vec2(along, 0.0),
        phase: TouchPhase::Move,
        modifiers: Modifiers::NONE,
    });
}

fn middle(h: &Harness<'_, State>, pos: Pos2, pressed: bool) {
    h.event(Event::PointerButton {
        pos,
        button: PointerButton::Middle,
        pressed,
        modifiers: Modifiers::NONE,
    });
}

/// Checks an input of `what`: its instant comes first, then a frame with a layout and its lanes. The frame that takes
/// the input moves the window after it laid its lanes out, so the layout may be the next one's.
fn check_frame(sink: &Collect, what: &str) {
    let input = named(sink, "timeline.input")
        .find(|m| kind(m) == what)
        .unwrap_or_else(|| panic!("an instant of the {what}"));
    let holds = |span: &Kept, inner: &str| named(sink, inner).any(|m| is_inside(m, span));
    let frame = named(sink, "timeline.frame")
        .find(|f| input.end <= f.start && holds(f, "timeline.lane.layout"))
        .unwrap_or_else(|| panic!("a frame that lays lanes out after the {what}"));
    let layout = named(sink, "timeline.list.layout")
        .find(|m| is_inside(m, frame))
        .unwrap_or_else(|| panic!("the layout of the list in the frame after the {what}"));
    let laid: Vec<&Kept> = named(sink, "timeline.lane.layout").filter(|m| is_inside(m, layout)).collect();
    let indices: Vec<&Owned> = laid.iter().filter_map(|m| m.args.first()).map(|(_, v)| v).collect();
    assert_eq!(indices, [&Owned::U64(0), &Owned::U64(1), &Owned::U64(2)], "the three lanes in order");
    for painter in [
        "timeline.paint.window",
        "timeline.lane.paint",
        "timeline.lane.texts",
        "timeline.paint.ruler",
    ] {
        assert!(holds(frame, painter), "{painter} in the frame of the {what}");
    }
}

#[test]
fn a_pan_and_a_wheel_are_marked_before_the_frame_they_cause() {
    let mut h = harness(1);
    settle(&mut h, 8);
    h.event(Event::PointerMoved(AT));
    settle(&mut h, 8);
    set_filter(Filter::up_to(Level::Trace));

    let window = h.state().view.window();
    wheel(&h, 60.0);
    h.step();
    let mut wheeled = drained();
    assert!(!named(&wheeled, "timeline.input").any(|m| kind(m) != "wheel"), "the wheel alone came");
    h.step();
    wheeled.marks.extend(drained().marks);
    assert_ne!(h.state().view.window(), window, "the wheel moved the window");
    check_frame(&wheeled, "wheel");

    let window = h.state().view.window();
    middle(&h, AT, true);
    h.step();
    h.event(Event::PointerMoved(AT + vec2(80.0, 0.0)));
    h.step();
    h.step();
    middle(&h, AT + vec2(80.0, 0.0), false);
    h.step();
    assert_ne!(h.state().view.window(), window, "the drag moved the window");
    let dragged = drained();
    check_frame(&dragged, "pointer.move");
    let buttons = named(&dragged, "timeline.input").filter(|m| kind(m) == "pointer.button").count();
    assert_eq!(buttons, 2, "the press and the release, once each");
}

/// The allocations of this thread in frames that pan there and back over the same windows.
fn pans(h: &mut Harness<'_, State>) -> u64 {
    let v = eventfull_view::Viewport::new(1000.0).expect("viewport");
    let before = crate::alloc::count();
    for by in [40.0, 40.0, -40.0, -40.0] {
        h.state_mut().view.pan_px(by, v).expect("pan");
        h.step();
        h.step();
    }
    crate::alloc::count() - before
}

#[test]
fn a_warm_frame_allocates_no_more_with_marks_on() {
    let mut h = harness(4);
    settle(&mut h, 8);
    set_filter(Filter::OFF);
    (0..8).for_each(|_| _ = pans(&mut h));
    let off = pans(&mut h);
    assert_eq!(pans(&mut h), off, "the frames are warm: the same again allocates the same");
    set_filter(Filter::up_to(Level::Trace));
    // the first marks register their callsites and take the thread's buffer
    pans(&mut h);
    drained();
    let on = pans(&mut h);
    let sink = drained();
    assert_eq!(on, off, "marks allocate nothing");
    assert_eq!(named(&sink, "timeline.frame").count(), 8, "each of the frames counted was marked");
    assert!(named(&sink, "timeline.lane.layout").count() >= 12, "with the lanes it laid out");
}

#[test]
fn marks_off_record_nothing() {
    set_filter(Filter::OFF);
    let mut h = harness(1);
    settle(&mut h, 8);
    wheel(&h, 60.0);
    h.step();
    let sink = drained();
    assert!(sink.marks.is_empty(), "no mark while off: {:?}", sink.marks);
}
