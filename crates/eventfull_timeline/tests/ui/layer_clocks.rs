//! Layers of one track on two clocks (TL-263): a run counting a file's own clock, placed on the host's by a manual
//! map, draws its items or samples where the map places them, beside a run on the host's clock, and so when a lane
//! peeks at it hidden (TRK-23). Grid layers: `grid_follow.rs`.

use egui::PointerButton;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use eventfull_samples::store::{CHUNK, PLACED_AT, PLACED_ITEMS, PLACED_STEP, SampleStore};
use eventfull_store::LaneTrack;
use eventfull_timeline::surface::Body;
use eventfull_timeline::widget::PEEK_EXTRA_LABEL;

use crate::widget::{State, harness_of, over_seconds, settle, state_of};

/// The host ticks of the file run's items: two a file tick from [PLACED_AT].
fn file_ticks() -> Vec<i64> {
    (0..PLACED_ITEMS).map(|i| PLACED_AT.0 + 2 * i * PLACED_STEP.0).collect()
}

/// An events track whose second layer counts a file's clock draws that layer's items at their mapped ticks, two host
/// ticks a file tick from 2 s, and along the axis where those ticks lie.
#[test]
fn an_events_layer_on_another_clock_draws_at_its_mapped_ticks() {
    let sample = SampleStore::new(9).expect("sample store");
    let (track, _) = sample.placed_events("file.steps", false).expect("two layers");
    let mut h = harness_of(over_seconds(state_of(sample), 4.0));
    settle(&mut h, 8);
    let t = h.state().timeline.as_ref().expect("timeline");
    let Some(Body::Events(lane)) = t.body(track) else {
        panic!("laid out: {:?}", t.lane_error(track))
    };
    let host = (0..PLACED_ITEMS).map(|i| i * PLACED_STEP.0);
    let want: Vec<i64> = host.chain(file_ticks()).collect();
    let starts: Vec<i64> = lane.marks.iter().map(|m| m.start.0).collect();
    assert_eq!(starts, want, "each item a mark at its tick on the host's clock");
    // one scale along the axis for both layers: each mark where its tick lies
    let centre = |m: &eventfull_view::events::Mark| f64::midpoint(m.reach.0, m.reach.1);
    let (first, last) = (lane.marks.first().expect("marks"), lane.marks.last().expect("marks"));
    let per_tick = (centre(last) - centre(first)) / (last.start.0 - first.start.0) as f64;
    for m in &lane.marks {
        let at = centre(first) + (m.start.0 - first.start.0) as f64 * per_tick;
        assert!((centre(m) - at).abs() < 0.5, "item at {} drawn at {}, {at} wanted", m.start.0, centre(m));
    }
}

/// A file run hidden under another run's unranged put, peeked at as a lane of its own, draws its items at their mapped ticks.
#[test]
fn a_peeked_layer_on_another_clock_draws_at_its_mapped_ticks() {
    let sample = SampleStore::new(9).expect("sample store");
    let (track, file) = sample.placed_events("file.steps", true).expect("the file run hidden");
    let mut h = harness_of(over_seconds(state_of(sample), 4.0));
    settle(&mut h, 8);
    let hidden: Vec<_> = {
        let t = h.state().timeline.as_ref().expect("timeline");
        let rows = t.lane_sources(track).map(|l| l.rows.clone()).unwrap_or_default();
        rows.into_iter().filter(|r| r.hidden_by.is_some()).map(|r| r.run).collect()
    };
    assert_eq!(hidden, [file], "the file run alone hidden");
    open_badge_of(&mut h, track);
    // the three layers are runs of this project, one row with a fold (TL-327)
    h.get_by_label("3 runs of this project").click();
    h.run_steps(30);
    h.get_by_label(PEEK_EXTRA_LABEL).click();
    h.run_steps(5);
    let pinned = LaneTrack::of(track).pinned(file);
    let t = h.state().timeline.as_ref().expect("timeline");
    let Some(Body::Events(peeked)) = t.body(pinned) else {
        panic!("the file run laid out as a lane of its own: {:?}", t.lane_error(pinned))
    };
    let starts: Vec<i64> = peeked.marks.iter().map(|m| m.start.0).collect();
    assert_eq!(starts, file_ticks(), "the file run's items at their host ticks");
}

/// A series track whose second layer counts a file's clock draws that layer's samples over the host's ticks the map
/// places them on: a chunk of the host's from 2 s, a chunk after the host's layer ends.
#[test]
fn a_series_layer_on_another_clock_draws_at_its_mapped_ticks() {
    let sample = SampleStore::new(9).expect("sample store");
    let track = sample.placed_series("file.level").expect("two layers");
    let mut h = harness_of(over_seconds(state_of(sample), 4.0));
    settle(&mut h, 8);
    let t = h.state().timeline.as_ref().expect("timeline");
    let Some(Body::Series(lane)) = t.body(track) else {
        panic!("laid out: {:?}", t.lane_error(track))
    };
    // the columns drawn, split where a gap of more than ten points lies between two
    let mut along: Vec<f64> = lane.columns.iter().map(|c| c.along).collect();
    along.sort_by(f64::total_cmp);
    let mut blocks: Vec<(f64, f64)> = Vec::new();
    for a in along {
        match blocks.last_mut() {
            Some(b) if a - b.1 <= 10.0 => b.1 = a,
            _ => blocks.push((a, a)),
        }
    }
    let [(h0, h1), (f0, f1)] = blocks[..] else {
        panic!("two blocks of columns: {blocks:?}")
    };
    // one chunk of the host's is `chunk` points; the file's layer starts two chunks after the host's
    let chunk = h1 - h0;
    #[expect(clippy::cast_precision_loss, reason = "ticks of the sample, to chunks")]
    let at = (PLACED_AT.0 / CHUNK.0) as f64;
    assert!((f0 - h0 - at * chunk).abs() < 2.0, "the file's layer from {f0}, {} wanted", h0 + at * chunk);
    assert!((f1 - f0 - chunk).abs() < 2.0, "the file's layer {} points long, {chunk} wanted", f1 - f0);
}

/// The source badge of `track` clicked.
fn open_badge_of(h: &mut Harness<'_, State>, track: eventfull_core::TrackId) {
    let (badge, _) = h.state().timeline.as_ref().expect("timeline").source_badge(track).expect("a badge");
    let press = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    h.event(egui::Event::PointerMoved(badge.center()));
    h.event(press(badge.center(), true));
    h.step();
    h.event(press(badge.center(), false));
    h.run_steps(3);
}
