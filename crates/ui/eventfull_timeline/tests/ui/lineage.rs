//! A derived lane shows its source (TL-240): hovering a head's i button draws a line to the heads of the tracks it
//! derives from and from those derived from it; a lane scrolled away gets its name at the heads' edge.

use egui::{Event, Modifiers, MouseWheelUnit, Pos2, TouchPhase, vec2};
use egui_kittest::{Harness, SnapshotOptions};
use eventfull_core::TrackId;
use eventfull_samples::store::SampleStore;
use eventfull_time::{Tick, TickSpan};
use eventfull_timeline::widget::{LinkDrawn, TimelineOptions};
use eventfull_view::Orientation;
use eventfull_view::lineage::Role;

use crate::widget::{SIZE, State, harness_of, harness_sized, settle, state_of};

/// The derived track's instants, in ns of the host clock.
const TICKS: [i64; 4] = [100_000_000, 400_000_000, 900_000_000, 1_500_000_000];
/// The span of the source a span relation reads, in ns of the host clock.
const SPAN: (i64, i64) = (400_000_000, 1_000_000_000);
/// A window so low that the lanes scroll.
const LOW: f32 = 260.0;
/// One wheel step while scrolling the source away, in points.
const WHEEL_STEP_PX: f32 = 6.0;
/// A lane taller than [LOW] leaves room for.
const TALL_PX: u16 = 160;

/// The sample with `can0.rate`, derived from `can0.frames`: the sample, and the derived track.
fn derived() -> (SampleStore, TrackId) {
    let sample = SampleStore::new(240).expect("sample store");
    let rate = sample.derived("can0.rate", (&["can0.frames"], None), &TICKS).expect("the derived run");
    (sample, rate)
}

/// The sample with `can0.rate` derived from [SPAN] of `can0.frames`: the sample, and the derived track.
fn span_derived() -> (SampleStore, TrackId) {
    let sample = SampleStore::new(240).expect("sample store");
    let span = TickSpan::new(Tick(SPAN.0), Tick(SPAN.1));
    let rate = sample.derived("can0.rate", (&["can0.frames"], span), &TICKS[1..3]).expect("the derived run");
    (sample, rate)
}

/// Rests the pointer on the i button of `track`'s head; the lines drawn after.
fn hover_head(h: &mut Harness<'_, State>, track: TrackId) -> Vec<LinkDrawn> {
    let button = h.state().timeline.as_ref().expect("timeline").info_button(track).expect("the i button on screen");
    hover(h, button.center())
}

/// Rests the pointer at `at`; the lines drawn after.
fn hover(h: &mut Harness<'_, State>, at: Pos2) -> Vec<LinkDrawn> {
    h.hover_at(at);
    h.run_steps(2);
    h.state().timeline.as_ref().expect("timeline").lineage_links().to_vec()
}

/// The head of `track` as last drawn.
fn head(h: &Harness<'_, State>, track: TrackId) -> Option<egui::Rect> {
    h.state().timeline.as_ref().expect("timeline").head_rect(track)
}

/// Hovering a derived lane's head draws one line, to its source's head, which lights up; hovering the source draws the
/// same line from the derived lane; a lane with neither draws none.
#[test]
fn hovering_a_head_draws_a_line_to_its_source() {
    let (sample, rate) = derived();
    let [frames, errors, _] = sample.tracks;
    let mut h = harness_of(state_of(sample));
    settle(&mut h, 12);

    let links = hover_head(&mut h, rate);
    let source = head(&h, frames).expect("the source's head");
    assert_eq!(links.len(), 1, "one line: {links:?}");
    let l = &links[0];
    assert_eq!((l.other, l.role), (frames, Role::Source), "the line goes to can0.frames, its source");
    assert!(head(&h, rate).expect("the derived head").contains(l.from), "it starts on the hovered head");
    assert!(source.contains(l.to), "it ends on the source's head {source:?}: {:?}", l.to);
    assert_eq!(l.head, Some(source), "the source's head lights up");
    assert_eq!(l.label, None, "a head on screen needs no name at the edge");

    let links = hover_head(&mut h, frames);
    assert_eq!(links.len(), 1, "one line from the source: {links:?}");
    assert_eq!((links[0].other, links[0].role), (rate, Role::Derived), "the line comes from can0.rate");
    assert!(
        head(&h, rate).expect("the derived head").contains(links[0].to),
        "it ends on the derived lane's head"
    );

    assert_eq!(hover_head(&mut h, errors), Vec::new(), "a lane with no relation draws no line");
    h.hover_at(Pos2::new(SIZE[0] - 10.0, SIZE[1] / 2.0));
    h.run_steps(2);
    assert!(h.state().timeline.as_ref().expect("timeline").lineage_links().is_empty(), "off the heads, no line");
}

/// The lines show only while the pointer is on the head's i button: on the lane's name or elsewhere on its head, none.
#[test]
fn only_the_i_button_draws_the_lines() {
    let (sample, rate) = derived();
    let mut h = harness_of(state_of(sample));
    settle(&mut h, 12);
    let t = h.state().timeline.as_ref().expect("timeline");
    let (name, head, button) = (
        t.name_rect(rate).expect("the name on screen"),
        t.head_rect(rate).expect("the head on screen"),
        t.info_button(rate).expect("the i button on screen"),
    );
    assert_eq!(hover(&mut h, name.center()), Vec::new(), "on the name, no line");
    assert!(!button.contains(head.center()), "the head's middle is off the button: {head:?} {button:?}");
    assert_eq!(hover(&mut h, head.center()), Vec::new(), "on the head off the button, no line");
    assert_eq!(hover(&mut h, button.center()).len(), 1, "on the i button, the line to the source");
    assert_eq!(hover(&mut h, name.center()), Vec::new(), "back on the name, the line goes");
}

/// A relation the host names draws as one recorded: both lanes link, beside the recorded source.
#[test]
fn a_relation_the_host_names_draws_a_line() {
    let (sample, rate) = derived();
    let [frames, errors, phase] = sample.tracks;
    let mut h = harness_of(state_of(sample));
    settle(&mut h, 12);
    h.state_mut().timeline.as_mut().expect("timeline").name_sources(rate, vec![phase]);
    let mut others: Vec<(TrackId, Role)> = hover_head(&mut h, rate).iter().map(|l| (l.other, l.role)).collect();
    others.sort_by_key(|(t, _)| t.0);
    let mut want = vec![(frames, Role::Source), (phase, Role::Source)];
    want.sort_by_key(|(t, _)| t.0);
    assert_eq!(others, want, "the recorded source and the named one");
    let links = hover_head(&mut h, phase);
    assert_eq!(links.iter().map(|l| (l.other, l.role)).collect::<Vec<_>>(), [(rate, Role::Derived)]);

    h.state_mut().timeline.as_mut().expect("timeline").name_sources(rate, Vec::new());
    let links = hover_head(&mut h, rate);
    assert_eq!(links.iter().map(|l| l.other).collect::<Vec<_>>(), [frames], "the name dropped, the record stays");
    assert_eq!(hover_head(&mut h, errors), Vec::new());
}

/// With the source scrolled away the line ends at the heads' near edge, the source's name there.
#[test]
fn a_source_scrolled_away_is_named_at_the_edge() {
    let (sample, rate) = derived();
    let [frames, errors, _] = sample.tracks;
    let mut state = state_of(sample);
    for t in [frames, errors, rate] {
        state.layout.lane_mut(t).set_size_px(Orientation::Horizontal, Some(TALL_PX));
    }
    let mut h = harness_sized(state, TimelineOptions::default(), [SIZE[0], LOW]);
    settle(&mut h, 12);
    // small steps: the derived head's top, where its i button sits, stays just past the ruler
    for _ in 0..80 {
        if head(&h, frames).is_none() && head(&h, rate).is_some() {
            break;
        }
        let at = h.state().timeline.as_ref().expect("timeline").bodies_rect().expect("the lanes").center();
        h.event(Event::PointerMoved(at));
        h.event(Event::MouseWheel {
            source: egui::MouseWheelSource::Unknown,
            unit: MouseWheelUnit::Point,
            delta: vec2(0.0, -WHEEL_STEP_PX),
            phase: TouchPhase::Move,
            modifiers: Modifiers::NONE,
        });
        h.run_steps(20);
    }
    assert_eq!(head(&h, frames), None, "can0.frames scrolled away");
    let links = hover_head(&mut h, rate);
    assert_eq!(links.len(), 1, "one line: {links:?}");
    let l = &links[0];
    assert_eq!((l.other, l.head), (frames, None), "no head to light up");
    let (name, at) = l.label.clone().expect("the source named at the edge");
    assert_eq!(name, "can0.frames");
    assert!(
        l.to.y < l.from.y && l.to.x == l.from.x,
        "the line runs straight up to the edge: {:?} from {:?}",
        l.to,
        l.from
    );
    assert!((at.top() - l.to.y).abs() < 1.0, "the name hangs from the edge: {at:?} at {:?}", l.to);

    let options = SnapshotOptions::new().threshold(1.0).max_failed_pixels(40);
    h.snapshot_options("lineage_scrolled", &options);
}

/// A track derived from a span of its source draws its line in the span colour, and dims the source's lane outside
/// the span; a whole relation dims nothing.
#[test]
fn a_span_relation_dims_its_source_outside_the_span() {
    let (sample, rate) = span_derived();
    let [frames, ..] = sample.tracks;
    let mut h = harness_of(state_of(sample));
    settle(&mut h, 12);

    let links = hover_head(&mut h, rate);
    assert_eq!(links.len(), 1, "one line: {links:?}");
    let l = &links[0];
    assert_eq!((l.other, l.role, l.span), (frames, Role::Source, true), "a span relation to can0.frames");
    let lane = h.state().timeline.as_ref().expect("timeline").lane_rect(frames).expect("the source's lane");
    assert_eq!(l.dimmed.len(), 2, "dimmed before and after the span: {:?}", l.dimmed);
    let (before, after) = (l.dimmed[0], l.dimmed[1]);
    assert!(before.max.x < after.min.x, "a lit stretch between: {before:?} {after:?}");
    for r in &l.dimmed {
        assert_eq!(r.y_range(), lane.y_range(), "across the source's lane: {r:?} {lane:?}");
    }

    let links = hover_head(&mut h, frames);
    assert_eq!(links.len(), 1, "one line from the source: {links:?}");
    assert!(links[0].span, "the span relation seen from the source");
    assert!(links[0].dimmed.is_empty(), "hovering the source dims nothing");
}

/// The dimmed source of a span relation.
#[test]
fn lineage_span_looks() {
    let (sample, rate) = span_derived();
    let mut h = harness_of(state_of(sample));
    settle(&mut h, 12);
    hover_head(&mut h, rate);
    let options = SnapshotOptions::new().threshold(1.0).max_failed_pixels(40);
    h.snapshot_options("lineage_span", &options);
}

/// The line and the lit heads, both ends on screen.
#[test]
fn lineage_line_looks() {
    let (sample, rate) = derived();
    let mut h = harness_of(state_of(sample));
    settle(&mut h, 12);
    hover_head(&mut h, rate);
    let options = SnapshotOptions::new().threshold(1.0).max_failed_pixels(40);
    h.snapshot_options("lineage_line", &options);
}
