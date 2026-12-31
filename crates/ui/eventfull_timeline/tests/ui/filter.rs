//! A lane's filter in the widget (TL-387): what matches is drawn as it is and the layout stays, on every lane kind; the
//! buttons, the keys and the host's calls go to the matches or say why not.

use std::ops::Range;
use std::sync::Arc;

use egui::{Key, Modifiers, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use eventfull_core::TrackId;
use eventfull_samples::store::SampleStore;
use eventfull_store::Aborted;
use eventfull_time::{Tick, TickSpan};
use eventfull_timeline::lane::LaneReader;
use eventfull_timeline::small::{LaneSource, SmallLane, Span};
use eventfull_timeline::surface::{Body, Surface, SurfaceProvider};
use eventfull_timeline::theme::Theme;
use eventfull_timeline::widget::{JUMP_REACH_PX, Timeline, TimelineOptions};
use eventfull_view::Direction::{Backward, Forward};
use eventfull_view::filter::{
    FilterRefused, FilterState, ItemMatchesBuilder, LaneFilter, MatchCount, Matches, NoMatch, SpanMatchesBuilder, Unjudged, Verdict,
};
use eventfull_view::{LayerRef, OverlayDefOwned};

use crate::jump::{MS, button, disabled, every_kind, harness, lane, starts};
use crate::widget::{State, harness_sized, last_filter, settle, until};

fn timeline<'a>(h: &'a mut Harness<'_, State>) -> &'a mut Timeline {
    h.state_mut().timeline.as_mut().expect("a timeline")
}

/// Items `judged` of the sample's run judged, `matches` of them matching.
fn items(h: &Harness<'_, State>, judged: Range<u64>, matches: &[u64]) -> LaneFilter {
    let mut b = ItemMatchesBuilder::new();
    b.judge(judged, matches.iter().copied()).expect("a piece");
    LaneFilter::of(h.state().sample.run, b.snapshot())
}

/// The time from 0 to `end` of the sample's run judged, `matches` of it matching.
fn spans(h: &Harness<'_, State>, end: i64, matches: &[(i64, i64)]) -> LaneFilter {
    let span = |(a, b): (i64, i64)| TickSpan::new(Tick(a), Tick(b)).expect("in order");
    let mut b = SpanMatchesBuilder::new();
    b.judge(span((0, end)), matches.iter().copied().map(span)).expect("a piece");
    LaneFilter::of(h.state().sample.run, b.snapshot())
}

/// Filters `track`'s lane and steps until it is drawn so.
fn set(h: &mut Harness<'_, State>, track: TrackId, filter: LaneFilter) {
    timeline(h).set_filter(track, Some(filter));
    settle(h, 8);
}

fn state_of(h: &Harness<'_, State>, track: TrackId) -> FilterState {
    let t = h.state().timeline.as_ref().expect("a timeline");
    *t.filter_state(track).expect("a filter on a lane in sight")
}

/// The count of a lane that takes its filter.
fn count(h: &Harness<'_, State>, track: TrackId) -> MatchCount {
    match state_of(h, track) {
        FilterState::Shown(count) => count,
        FilterState::Refused(why) => panic!("{why}"),
    }
}

/// The verdict of each mark of `track`'s event lane with its items.
fn marks(h: &Harness<'_, State>, track: TrackId) -> Vec<(Range<u64>, Verdict)> {
    let t = h.state().timeline.as_ref().expect("a timeline");
    let Some(Body::Events(lane)) = t.body(track) else {
        panic!("an event lane")
    };
    let shading = last_filter(h.state(), track).expect("drawn by its filter");
    lane.marks.iter().enumerate().map(|(i, m)| (m.ordinals.clone(), shading.mark(i))).collect()
}

/// The stretches of `track`'s lane drawn dimmed: from, to, and why.
fn dimmed(h: &Harness<'_, State>, track: TrackId) -> Vec<(f64, f64, Verdict)> {
    let shading = last_filter(h.state(), track).expect("drawn by its filter");
    shading.stretches().iter().map(|s| (s.along0, s.along1, s.verdict)).collect()
}

/// A jump of the host to the match of `track` in `dir`: where the cursor stands, or why it stays.
fn jump(h: &mut Harness<'_, State>, track: TrackId, dir: eventfull_view::Direction) -> Result<i64, NoMatch> {
    let State { timeline, view, .. } = h.state_mut();
    let timeline = timeline.as_mut().expect("a timeline");
    let found = timeline.find_match(view, track, dir);
    let before = view.cursor();
    let at = timeline.jump_to_match(view, track, dir);
    assert_eq!(found.map(|(_, at)| at), at, "asked and done answer the same");
    match &at {
        Ok(at) => assert_eq!(view.cursor(), Some(*at)),
        Err(_) => assert_eq!(view.cursor(), before, "a jump that goes nowhere moves nothing"),
    }
    at.map(|t| t.0)
}

#[test]
fn a_filter_dims_what_does_not_match_and_moves_nothing() {
    let sample = SampleStore::new(41).expect("sample store");
    let frames = sample.tracks[0];
    let all = starts(&sample, frames).len() as u64;
    let mut h = harness(sample, 0.0, 2.0);
    let laid = |h: &Harness<'_, State>| match h.state().timeline.as_ref().and_then(|t| t.body(frames)) {
        Some(Body::Events(lane)) => (lane.marks.clone(), lane.labels.clone()),
        _ => panic!("an event lane"),
    };
    let before = (laid(&h), lane(&h, frames));
    let filter = items(&h, 0..all, &[7, all - 3]);
    set(&mut h, frames, filter);
    assert_eq!((laid(&h), lane(&h, frames)), before, "the same marks in the same places");
    for (ordinals, verdict) in marks(&h, frames) {
        let holds = ordinals.contains(&7) || ordinals.contains(&(all - 3));
        assert_eq!(verdict, if holds { Verdict::Match } else { Verdict::NoMatch }, "{ordinals:?}");
    }
    let seen = count(&h, frames);
    assert_eq!((seen.matches(), seen.is_final()), (2, true));

    // half of it judged: the rest is told apart from what does not match
    let drawn = marks(&h, frames);
    let half = drawn[drawn.len() / 2].0.start;
    let filter = items(&h, 0..half, &[7]);
    set(&mut h, frames, filter);
    let seen = marks(&h, frames);
    let is_open = |(o, v): &(Range<u64>, Verdict)| (o.start >= half) == (*v == Verdict::NotJudged);
    assert!(seen.iter().all(is_open), "judged up to {half}: {seen:?}");
    assert!(!count(&h, frames).is_final());

    timeline(&mut h).set_filter(frames, None);
    settle(&mut h, 8);
    assert!(last_filter(h.state(), frames).is_none(), "drawn as it is again");
}

#[test]
fn the_match_buttons_and_keys_go_to_matches_and_say_why_not() {
    let sample = SampleStore::new(41).expect("sample store");
    let frames = sample.tracks[0];
    let starts = starts(&sample, frames);
    let all = starts.len() as u64;
    let mut h = harness(sample, 0.0, 2.0);
    let body = lane(&h, frames);
    let right = pos2(body.right() - JUMP_REACH_PX / 2.0, body.center().y);
    let left = pos2(body.left() + JUMP_REACH_PX / 2.0, body.center().y);
    h.state_mut().view.set_cursor(Some(Tick(starts[5])));
    button(&mut h, right, "Next start or end", true);
    assert!(h.query_by_label_contains("Next match").is_none(), "no button without a filter");

    // two neighbours a fraction of a point apart: each is a stop
    let filter = items(&h, 0..all / 2, &[20, 21]);
    set(&mut h, frames, filter);
    for o in [20, 21] {
        button(&mut h, right, "Next match", true);
        h.key_press_modifiers(Modifiers::ALT, Key::CloseBracket);
        h.step();
        assert_eq!(h.state().view.cursor(), Some(Tick(starts[o])), "match {o}");
        settle(&mut h, 8);
    }
    let left_over = all - all / 2;
    let why = NoMatch::NoneFound(Forward, Unjudged::Items(left_over));
    disabled(&mut h, right, "Next match", &why.to_string());
    assert_eq!(jump(&mut h, frames, Forward), Err(why), "the host is told the same");
    button(&mut h, left, "Previous match", true);
    h.key_press_modifiers(Modifiers::ALT, Key::OpenBracket);
    h.step();
    assert_eq!(h.state().view.cursor(), Some(Tick(starts[20])));
    settle(&mut h, 8);
    disabled(&mut h, left, "Previous match", "No previous match on this lane");
}

/// The host's jump needs no pointer and no lane in sight, and says whether it can without doing it.
#[test]
fn a_host_jumps_on_a_lane_out_of_sight() {
    let (sample, mode) = every_kind("job.steps");
    let run = sample.run;
    let mut h = harness_sized(crate::widget::state_of(sample), TimelineOptions::default(), [900.0, 160.0]);
    settle(&mut h, 8);
    let shown = |h: &Harness<'_, State>| h.state().timeline.as_ref().and_then(|t| t.lane_rect(mode)).is_some();
    assert!(!shown(&h), "the window is too low for this lane");
    assert_eq!(jump(&mut h, mode, Forward), Err(NoMatch::NoFilter));
    let filter = items(&h, 0..6, &[1, 4]);
    set(&mut h, mode, filter);
    h.state_mut().view.set_cursor(Some(Tick(0)));
    let first = jump(&mut h, mode, Forward).expect("a match");
    let second = jump(&mut h, mode, Forward).expect("a match");
    assert!(0 < first && first < second);
    let State { timeline, view, .. } = h.state_mut();
    let back = timeline.as_mut().expect("a timeline").find_match(view, mode, Backward).expect("a match");
    let item = back.0.expect("an item");
    assert_eq!((item.run, item.track, item.ordinal, back.1.0), (run, mode, 1, first));
    assert_eq!(view.cursor(), Some(Tick(second)), "asking moves nothing");
    assert!(!shown(&h));
}

#[test]
fn a_series_a_heat_map_and_a_mapped_lane_take_stretches_of_time() {
    for label in ["tank.level", "mic0"] {
        let (sample, track) = every_kind(label);
        let mut h = harness(sample, 0.0, 1.0);
        let px = f64::from(lane(&h, track).width()) / 1000.0;
        let filter = spans(&h, 800 * MS, &[(100 * MS, 200 * MS), (300 * MS, 301 * MS)]);
        set(&mut h, track, filter);
        let seen = dimmed(&h, track);
        assert_eq!(seen[0].2, Verdict::NoMatch, "{label}");
        let is_dim = |ms: f64| seen.iter().find(|(a, b, _)| (*a..*b).contains(&(ms * px))).map(|s| s.2);
        let asked = [50.0, 150.0, 250.0, 300.5, 400.0].map(is_dim);
        assert_eq!(
            asked,
            [Some(Verdict::NoMatch), None, Some(Verdict::NoMatch), None, Some(Verdict::NoMatch)],
            "{label}: {seen:?}"
        );
        assert_eq!(is_dim(850.0), Some(Verdict::NotJudged), "{label}: {seen:?}");
        h.state_mut().view.set_cursor(Some(Tick(150 * MS)));
        assert_eq!(jump(&mut h, track, Forward), Ok(300 * MS), "{label}");
        assert_eq!(jump(&mut h, track, Forward), Err(NoMatch::NoneFound(Forward, Unjudged::Time)), "{label}");
        assert_eq!(jump(&mut h, track, Backward), Ok(100 * MS), "{label}");
        let wrong = items(&h, 0..10, &[1]);
        set(&mut h, track, wrong);
        assert_eq!(state_of(&h, track), FilterState::Refused(FilterRefused::NeedsSpans), "{label}");
        assert!(last_filter(h.state(), track).is_none(), "refused: drawn as without one");
        let why = NoMatch::Refused(FilterRefused::NeedsSpans);
        assert_eq!(jump(&mut h, track, Forward), Err(why), "{label}");
    }
}

/// Frames counted by a camera's clock mapped to the view's: judged by their own ticks, drawn and found where the map
/// puts them.
#[test]
fn a_lane_on_a_mapped_clock_finds_its_matches_through_the_map() {
    let sample = SampleStore::with_media_clock(17).expect("sample store");
    let [frames, _] = sample.media.expect("media tracks");
    let mut h = harness(sample, 0.0, 1.0);
    let filter = items(&h, 0..9, &[3, 8]);
    set(&mut h, frames, filter);
    h.state_mut().view.set_cursor(Some(Tick(0)));
    let frame = |k: i64| 250 * MS + k * 40_040_000;
    assert_eq!(jump(&mut h, frames, Forward), Ok(frame(3)));
    assert_eq!(jump(&mut h, frames, Forward), Ok(frame(8)));
    assert_eq!(jump(&mut h, frames, Backward), Ok(frame(3)));
}

/// States are numbered by tick: a result without the starts it was judged by is refused, one with them is taken.
#[test]
fn a_state_lane_asks_for_the_starts_it_was_judged_by() {
    let (sample, mode) = every_kind("machine.mode");
    let starts = starts(&sample, mode);
    let mut h = harness(sample, 0.0, 2.0);
    let n = starts.len() as u64;
    let plain = items(&h, 0..n, &[2]);
    set(&mut h, mode, plain);
    assert_eq!(state_of(&h, mode), FilterState::Refused(FilterRefused::NeedsStarts));
    let mut b = ItemMatchesBuilder::new();
    let start_of = |o: u64| usize::try_from(o).ok().and_then(|o| starts.get(o)).map(|t| Tick(*t));
    b.judge_states(0..n, ([2], []), start_of).expect("a piece");
    let filter = LaneFilter::of(h.state().sample.run, b.snapshot());
    set(&mut h, mode, filter);
    assert_eq!((count(&h, mode).matches(), count(&h, mode).is_final()), (1, true));
    h.state_mut().view.set_cursor(Some(Tick(0)));
    assert_eq!(jump(&mut h, mode, Forward), Ok(starts[2]));
}

/// A result behind a live track: what came since is not judged yet, a new snapshot takes it in, and the count is not
/// final before the run closes.
#[test]
fn a_result_behind_a_live_track_says_what_is_not_judged() {
    // items 1 ms apart, each a mark of its own
    let mut h = harness(SampleStore::new(7).expect("sample store"), 0.0, 0.2);
    let mut live = h.state().sample.live("bus.live").expect("live run");
    live.push(100).expect("push");
    let (track, run) = (live.track, live.run());
    let shown = |s: &State| {
        let t = s.timeline.as_ref()?;
        match t.filter_state(track)? {
            FilterState::Shown(MatchCount::Items { tally, shown, is_final, .. }) => Some((tally.matches, tally.judged, *shown, *is_final)),
            // not in the list yet
            FilterState::Refused(FilterRefused::Unread) => None,
            other => panic!("{other:?}"),
        }
    };
    let mut b = ItemMatchesBuilder::new();
    b.judge(0..100, [40]).expect("a piece");
    timeline(&mut h).set_filter(track, Some(LaneFilter::of(run, b.snapshot())));
    until(&mut h, "judged so far", |s| shown(s) == Some((1, 100, 100, false)));
    live.push(50).expect("push");
    until(&mut h, "the newer items not judged", |s| shown(s) == Some((1, 100, 150, false)));
    assert!(marks(&h, track).iter().any(|(o, v)| o.end > 100 && *v == Verdict::NotJudged));
    b.judge(100..150, [149]).expect("a piece");
    timeline(&mut h).set_filter(track, Some(LaneFilter::of(run, b.snapshot())));
    until(&mut h, "all judged, still live", |s| shown(s) == Some((2, 150, 150, false)));
    // closed, a run no put shows has no lane
    h.state().sample.store.put(run, &[track], None, Aborted::Refuse).expect("put");
    live.close().expect("close");
    until(&mut h, "final once closed", |s| shown(s) == Some((2, 150, 150, true)));
}

/// An item that comes past the reorder window goes to the backfill run, which the lane does not show: a result of that run
/// is taken and changes nothing.
#[test]
fn a_result_of_a_backfill_run_is_taken_beside_the_runs_own() {
    let mut h = harness(SampleStore::new(7).expect("sample store"), 0.0, 0.2);
    let mut live = h.state().sample.live("bus.live").expect("live run");
    live.push(150).expect("push");
    let (track, run) = (live.track, live.run());
    live.push_at(Tick(MS / 2)).expect("a late item");
    let store = Arc::clone(&h.state().sample.store);
    let backfill = store.snapshot().expect("a snapshot").runs[&run].backfill.as_ref().expect("a backfill run").run;
    let (mut own, mut late) = (ItemMatchesBuilder::new(), ItemMatchesBuilder::new());
    own.judge(0..150, [40]).expect("a piece");
    late.judge(0..1, [0]).expect("a piece");
    let filter = LaneFilter::new([(run, own.snapshot().into()), (backfill, late.snapshot().into())]).expect("two runs");
    timeline(&mut h).set_filter(track, Some(filter));
    let shown = |s: &State| match s.timeline.as_ref()?.filter_state(track)? {
        FilterState::Shown(MatchCount::Items { tally, shown, .. }) => Some((tally.matches, *shown)),
        _ => None,
    };
    until(&mut h, "the run's own items counted", |s| shown(s).is_some());
    assert_eq!(shown(h.state()), Some((1, 150)));
}

/// A lane draws the items that came past the reorder window too.
#[test]
#[ignore = "TL-388: a lane reads its layer's run alone, never the backfill run its late items went to"]
fn a_lane_draws_its_late_items() {
    let mut h = harness(SampleStore::new(7).expect("sample store"), 0.0, 0.2);
    let mut live = h.state().sample.live("bus.live").expect("live run");
    live.push(150).expect("push");
    live.push_at(Tick(MS / 2)).expect("a late item");
    let drawn = |s: &State| match s.timeline.as_ref()?.body(live.track)? {
        Body::Events(l) => Some(l.marks.iter().take(l.errors_from).map(|m| m.count).sum::<u64>()),
        _ => None,
    };
    until(&mut h, "the lane laid out", |s| drawn(s).is_some());
    settle(&mut h, 8);
    assert_eq!(drawn(h.state()), Some(151));
}

/// A series drawn over another in one lane takes no filter: a veil over it would dim the other too. The lane under it
/// takes one.
#[test]
fn a_series_drawn_over_another_says_why_it_takes_no_filter() {
    let sample = SampleStore::with_more_series(41).expect("sample store");
    let (phase, torque) = (sample.tracks[2], sample.more[0]);
    let mut h = harness(sample, 0.0, 1.0);
    h.state_mut().layout.overlays.push(OverlayDefOwned {
        host: phase,
        layers: vec![LayerRef::of(torque.into())],
        host_project: None,
    });
    settle(&mut h, 100);
    let filter = spans(&h, 800 * MS, &[(100 * MS, 200 * MS)]);
    set(&mut h, torque, filter.clone());
    assert_eq!(state_of(&h, torque), FilterState::Refused(FilterRefused::DrawnOver));
    set(&mut h, phase, filter);
    assert_eq!(count(&h, phase).matches(), 1);
    assert_eq!(dimmed(&h, phase)[0].2, Verdict::NoMatch);
}

/// A small lane outside the timeline is dimmed the same way and answers with its count.
#[test]
fn a_small_lane_takes_a_filter() {
    let sample = SampleStore::short(1).expect("a store");
    let track = sample.tracks[2];
    let run = sample.run;
    let filter_of = |matches: Matches| LaneFilter::of(run, matches);
    let mut judged = SpanMatchesBuilder::new();
    let span = |a: i64, b: i64| TickSpan::new(Tick(a), Tick(b)).expect("in order");
    judged.judge(span(0, 100 * MS), [span(20 * MS, 40 * MS)]).expect("a piece");
    let mut wrong = ItemMatchesBuilder::new();
    wrong.judge(0..5, [1]).expect("a piece");
    let cases = [(judged.snapshot().into(), true), (wrong.snapshot().into(), false)];
    for (filter, is_taken) in cases.map(|(m, t): (Matches, bool)| (filter_of(m), t)) {
        let source = LaneSource { track: track.into(), field: None };
        let mut reader = LaneReader::new(Arc::clone(&sample.store), eventfull_samples::ns_clock().expect("a clock"));
        let mut h = Harness::builder().with_size(vec2(420.0, 80.0)).build_ui_state(
            move |ui, (seen, state): &mut (Stretches, Option<FilterState>)| {
                if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
                    return;
                }
                reader.follow(ui.ctx(), Tick(100 * MS));
                let theme = Theme::for_egui(egui::Theme::Light);
                let lane = SmallLane::new(&source, "Phase").size(vec2(400.0, 60.0)).filter(Some(&filter));
                let lane = lane.span(Span::Between(Tick(0), Tick(200 * MS)));
                *state = lane.show(ui, &mut reader, seen, &theme).filter;
            },
            (Stretches::default(), None),
        );
        h.run_steps(8);
        let (seen, state) = h.state();
        if is_taken {
            let Some(FilterState::Shown(count)) = state else {
                panic!("{state:?}")
            };
            assert_eq!((count.matches(), count.is_final()), (1, false));
            let verdicts: Vec<Verdict> = seen.0.iter().map(|s| s.2).collect();
            assert_eq!(verdicts, [Verdict::NoMatch, Verdict::NoMatch, Verdict::NotJudged], "{:?}", seen.0);
        } else {
            assert_eq!(*state, Some(FilterState::Refused(FilterRefused::NeedsSpans)));
            assert!(seen.0.is_empty(), "drawn as without a filter");
        }
    }
}

/// Keeps the dimmed stretches of the last body, and draws none.
#[derive(Default)]
struct Stretches(Vec<(f64, f64, Verdict)>);

impl SurfaceProvider for Stretches {
    fn begin(&mut self) {}
    fn surface(&mut self, _theme: &Theme, surface: &Surface<'_>) {
        let shades = surface.filter.map(|f| f.stretches()).unwrap_or_default();
        self.0 = shades.iter().map(|s| (s.along0, s.along1, s.verdict)).collect();
    }
    fn finish(&mut self) -> Option<egui::Shape> {
        None
    }
    fn moved(&mut self, _offset: egui::Vec2) -> Option<egui::Shape> {
        None
    }
}
