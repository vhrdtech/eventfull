//! The scale of a series lane's rows (TL-308): no text over another, and a mark where a row's range leaves zero out.

use egui::{Pos2, Rect, Shape, pos2};
use egui_kittest::Harness;
use eventfull_core::TrackId;
use eventfull_samples::store::SampleStore;
use eventfull_time::{AxisAnchor, FloatSecs};
use eventfull_timeline::widget::Timeline;
use eventfull_view::series::AutoRange;
use eventfull_view::{Orientation, ViewState, Window};

use crate::widget::{State, harness_of, settle, state_of, until};

/// The sample store's three channels, the second at an offset, on a range that follows the window, `across_px` thick.
fn capsules(across_px: u16, o: Orientation) -> (Harness<'static, State>, TrackId) {
    let mut h = harness_of(state_of(SampleStore::with_offset_channel(5).expect("sample store")));
    let track = h.state().sample.more[1];
    // alone, so it is on screen whatever its size
    let others: Vec<TrackId> = h.state().sample.tracks.iter().chain(&h.state().sample.more[..1]).copied().collect();
    for t in others {
        h.state_mut().layout.lane_mut(t).hidden = true;
    }
    h.state_mut().layout.arrangement.orientation = o;
    let lane = h.state_mut().layout.lane_mut(track);
    (lane.auto_range, lane.across_px) = (AutoRange::Round, Some(across_px));
    settle(&mut h, 8);
    (h, track)
}

/// The texts painted in the last frame inside `area`, and where.
fn texts(h: &Harness<'_, State>, area: Rect) -> Vec<(String, Rect)> {
    fn walk(s: &Shape, out: &mut Vec<(String, Rect)>) {
        match s {
            Shape::Text(t) => out.push((t.galley.job.text.clone(), Rect::from_min_size(t.pos, t.galley.size()))),
            Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for c in &h.output().shapes {
        walk(&c.shape, &mut out);
    }
    out.retain(|(t, r)| !t.is_empty() && area.contains(r.center()));
    out
}

fn timeline<'a>(h: &'a Harness<'_, State>) -> &'a Timeline {
    h.state().timeline.as_ref().expect("timeline")
}

/// The lane's body on screen.
fn body(h: &Harness<'_, State>, track: TrackId) -> Rect {
    let lane = timeline(h).lane_rect(track).expect("on screen");
    lane.intersect(timeline(h).bodies_rect().expect("bodies"))
}

/// At any thickness no two texts of the scale overlap; both bounds stay, zero goes first where there is no room.
#[test]
fn no_two_scale_texts_overlap() {
    let mut left_out = 0;
    for across in [120, 132, 160, 240, 330] {
        let (h, track) = capsules(across, Orientation::Horizontal);
        let head = timeline(&h).head_rect(track).expect("the head");
        let numbers: Vec<_> = texts(&h, head)
            .into_iter()
            .filter(|(t, _)| t.trim_start_matches('\u{2212}').starts_with(|c: char| c.is_ascii_digit()))
            .collect();
        assert!(numbers.len() >= 6, "{across} points: both bounds of three rows: {numbers:?}");
        for (i, (a, r)) in numbers.iter().enumerate() {
            for (b, q) in &numbers[i + 1..] {
                assert!(!r.intersects(*q), "{across} points: {a:?} at {r:?} over {b:?} at {q:?}");
            }
        }
        left_out += usize::from(numbers.iter().filter(|(t, _)| t == "0").count() < 2);
    }
    assert!((1..5).contains(&left_out), "zero left out where thin, shown where there is room: {left_out}");
}

/// The marks of zero past a row's range: the "0" texts in the lane's body.
fn marks(h: &Harness<'_, State>, track: TrackId) -> Vec<Pos2> {
    texts(h, body(h, track)).into_iter().filter(|(t, _)| t == "0").map(|(_, r)| r.center()).collect()
}

/// The offset row alone marks zero past its range, at its low edge, whichever way time runs; a click of the pointer's
/// rest there says what it is, and beside it the values show as ever.
#[test]
fn a_row_without_zero_marks_its_side() {
    for (o, across) in [(Orientation::Horizontal, 180), (Orientation::Vertical, 300)] {
        let (mut h, track) = capsules(across, o);
        let area = body(&h, track);
        let at = marks(&h, track);
        assert_eq!(at.len(), 1, "{o:?}: the offset row's: {at:?}");
        let part = match o {
            Orientation::Horizontal => (at[0].y - area.top()) / area.height(),
            Orientation::Vertical => (at[0].x - area.left()) / area.width(),
        };
        let (from, to) = match o {
            Orientation::Horizontal => (0.5, 0.67),
            Orientation::Vertical => (0.33, 0.5),
        };
        assert!(part > from && part < to, "{o:?}: at the row's low edge: {part}");
        h.hover_at(at[0]);
        until(&mut h, "the card", |s| s.timeline.as_ref().and_then(Timeline::hover_popup).is_some());
        let tip = "zero is outside this row's range";
        h.run_steps(4);
        let shown = texts(&h, Rect::EVERYTHING);
        assert!(shown.iter().any(|(t, _)| t == tip), "{o:?}: the mark's card: {shown:?}");
        h.hover_at(pos2(area.center().x, area.center().y));
        until(&mut h, "the values", |s| s.timeline.as_ref().and_then(Timeline::pointed_values).is_some());
        h.run_steps(4);
        assert!(!texts(&h, Rect::EVERYTHING).iter().any(|(t, _)| t == tip), "{o:?}: gone beside it");
    }
}

/// Where the project starts inside the window, the mark is inside the project, not in the outside before it (TL-311),
/// and its card is there too.
#[test]
fn the_mark_keeps_inside_the_project() {
    let (mut h, track) = capsules(180, Orientation::Horizontal);
    let (area, at) = (body(&h, track), marks(&h, track));
    let first = at.first().expect("the mark").x - area.left();
    let tape = timeline(&h).tape().expect("the project");
    // a second before its start, four in the window
    let clock = eventfull_samples::ns_clock().expect("clock");
    let anchor = AxisAnchor::new(clock.key(), tape.from);
    let window = Window::new(anchor, FloatSecs::of(-1.0), FloatSecs::of(4.0)).expect("window");
    h.state_mut().view = ViewState::new(clock, window).expect("view");
    settle(&mut h, 8);
    let (area, at) = (body(&h, track), marks(&h, track));
    assert_eq!(at.len(), 1, "{at:?}");
    let start = area.left() + area.width() / 4.0;
    assert!(
        (at[0].x - start - first).abs() < 1.5,
        "as far from the project's start: {at:?} from {start}, {first}"
    );
    h.hover_at(at[0]);
    until(&mut h, "the card", |s| s.timeline.as_ref().and_then(Timeline::hover_popup).is_some());
    h.run_steps(4);
    let tip = "zero is outside this row's range";
    assert!(texts(&h, Rect::EVERYTHING).iter().any(|(t, _)| t == tip), "the mark's card");
}

/// Thin rows have no room for the mark.
#[test]
fn a_thin_row_has_no_mark() {
    let (h, track) = capsules(60, Orientation::Horizontal);
    assert_eq!(marks(&h, track), [] as [Pos2; 0]);
}
