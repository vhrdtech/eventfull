//! A track's value holds from its last sample or state to its run's end, never past it (TRK-2, TL-46, TL-162): past
//! a stopped run's end, past a live run's edge and in the gap between two runs, no lane draws a held value, no icon
//! shows one and the cursor and the pointer read no data. The runs are written as a recorder writes one: put over
//! every tick from their start on, the frame's run end far past them.

use egui::{Key, Modifiers};
use egui_kittest::kittest::Queryable as _;
use egui_kittest::{Harness, SnapshotOptions};
use eventfull_core::TrackId;
use eventfull_samples::hosts::STEPS_A;
use eventfull_samples::store::{LiveRecording, PHASE_END, RECORDING_PERIOD, SampleStore};
use eventfull_store::LaneTrack;
use eventfull_time::Tick;
use eventfull_timeline::surface::Body;
use eventfull_timeline::widget::Timeline;
use eventfull_timeline::window::transport::{BACK_LABEL, NEXT_LABEL};
use eventfull_view::EdgesOf;
use eventfull_view::icons::LaneForm;
use eventfull_view::series::CursorSample;

use core::sync::atomic::{AtomicUsize, Ordering};
use eventfull_timeline::widget::{AroundLayout, TimelineOptions};

use crate::widget::{SIZE, State, harness_of, harness_sized, over_seconds, settle, state_of, until, with_gauges};

const MS: i64 = 1_000_000;
/// Samples a recording pushes: half a second.
const SAMPLES: usize = 5_000;
/// Where a recording from tick 0 ends: one period past its last sample.
const END: i64 = 500 * MS;
/// Where the project over [SampleStore::short] ends: past the phase's last sample.
const PROJECT_END: i64 = PHASE_END.0 - RECORDING_PERIOD.0 + 1;

/// A recording `name` from tick `from`: half a second of samples, idle from `from` + 100 ms, running from
/// `from` + 300 ms.
fn recording(sample: &SampleStore, name: &str, from: i64) -> LiveRecording {
    let mut rec = sample.live_recording(name, from).expect("a recording");
    rec.push(SAMPLES).expect("samples");
    rec.state(Tick(from + 100 * MS), b"idle").expect("a state");
    rec.state(Tick(from + 300 * MS), b"run").expect("a state");
    rec
}

/// The harness over `sample` for 2 s from tick 0, the frame's run end at 2 s, both tracks of `rec` drawn as icons
/// and data, the cursor at `cursor`.
fn shown(sample: SampleStore, tracks: [TrackId; 2], cursor: Tick) -> Harness<'static, State> {
    let mut state = over_seconds(state_of(sample), 2.0);
    for t in tracks {
        state.layout.lane_mut(t).form = LaneForm::IconsAndData;
    }
    state.view.set_cursor(Some(cursor));
    let mut h = harness_of(state);
    h.step();
    with_gauges(&mut h, &["rec.level"]);
    until(&mut h, "both lanes and their icon rows", |s| {
        s.timeline
            .as_ref()
            .is_some_and(|t| tracks.iter().all(|&k| t.body(k).is_some() && t.icon_row(k).is_some()))
    });
    settle(&mut h, 8);
    h
}

fn timeline<'a>(h: &'a Harness<'_, State>) -> &'a Timeline {
    h.state().timeline.as_ref().expect("timeline")
}

/// The ticks of `track`'s icons that show a value, and of those that show none.
fn icon_values(t: &Timeline, track: TrackId) -> (Vec<i64>, Vec<i64>) {
    let row = t.icon_row(track).expect("the icon row laid out");
    let (with, without): (Vec<_>, Vec<_>) = row.icons.iter().partition(|i| row.value(i).is_some());
    (with.iter().map(|i| i.tick.0).collect(), without.iter().map(|i| i.tick.0).collect())
}

/// Each band of the state lane of `track`: start and end tick.
fn bands(t: &Timeline, track: TrackId) -> Vec<(i64, i64)> {
    let Some(Body::Events(lane)) = t.body(track) else {
        panic!("the states laid out: {:?}", t.lane_error(track))
    };
    lane.marks.iter().map(|m| (m.start.0, m.end.0)).collect()
}

/// Where the value at the cursor of `track`'s series lane falls among its samples.
fn cursor_at(t: &Timeline, track: TrackId) -> Option<CursorSample> {
    let Some(Body::Series(l)) = t.body(track) else { return None };
    l.cursor.as_ref().map(|c| c.at)
}

/// The values the pointer reads over `track`'s lane at tick `at` of a 2 s window from tick 0.
fn pointed(h: &mut Harness<'_, State>, track: TrackId, at: Tick) -> Vec<String> {
    let rect = timeline(h).lane_rect(track).expect("the lane on screen");
    let body = timeline(h).bodies_rect().expect("bodies on screen");
    #[expect(clippy::cast_precision_loss, reason = "a tick within the window, to a share of it")]
    let share = at.0 as f32 / 2e9;
    h.hover_at(egui::pos2(body.min.x + body.width() * share, rect.bottom() - 4.0));
    until(h, "the values at the pointer", |s| {
        s.timeline
            .as_ref()
            .and_then(Timeline::pointed_values)
            .is_some_and(|(t, tick, _)| t == LaneTrack::of(track) && (tick.0 - at.0).abs() < 10 * MS)
    });
    let (_, _, values) = timeline(h).pointed_values().expect("pointed");
    values.map(str::to_owned).collect()
}

/// Whether each of `values` is a dash: there is none.
pub(crate) fn no_value(values: &[String]) -> bool {
    values.iter().all(|v| v.trim_start_matches(['\u{2007}', '\u{2008}']).starts_with('\u{2013}'))
}

/// Asserts that every icon of `track` up to `end`, inclusive, shows a value and none past it.
fn icons_hold_to(t: &Timeline, track: TrackId, (from, end): (i64, i64)) {
    let (with, without) = icon_values(t, track);
    assert!(with.iter().any(|&k| k > from + 200 * MS), "{track:?}: icons hold inside the run: {with:?}");
    assert!(with.iter().all(|&k| k >= from && k <= end), "{track:?}: no icon holds past {end}: {with:?}");
    assert!(without.iter().any(|&k| k > end), "{track:?}: icons past the end show none: {without:?}");
}

/// After a run stops, nothing of it holds past its end, however far the frame's run end lies: the series' cursor
/// and pointer read no data, its icons and the states' icons show none, the last state's band ends at the run's
/// end. Inside the run each holds its last sample or state.
#[test]
fn past_a_stopped_runs_end_no_track_holds_a_value() {
    let sample = SampleStore::new(9).expect("sample store");
    let rec = recording(&sample, "rec", 0);
    let tracks = [rec.series_track, rec.state_track];
    rec.close().expect("stopped");
    let mut h = shown(sample, tracks, Tick(1_000 * MS));
    let t = timeline(&h);
    assert_eq!(cursor_at(t, tracks[0]), Some(CursorSample::NoData), "the cursor past the run's end reads no data");
    icons_hold_to(t, tracks[0], (0, END));
    icons_hold_to(t, tracks[1], (0, END));
    assert_eq!(bands(t, tracks[1]), [(100 * MS, 300 * MS), (300 * MS, END)], "the last state to the run's end");
    assert!(no_value(&pointed(&mut h, tracks[0], Tick(1_200 * MS))), "the pointer past the end");
    let held = pointed(&mut h, tracks[0], Tick(END - RECORDING_PERIOD.0 / 2));
    assert!(!no_value(&held), "the last sample held up to the end: {held:?}");
}

/// A live run holds its newest sample and state up to its live edge and nothing past it.
#[test]
fn past_a_live_runs_edge_no_track_holds_a_value() {
    let sample = SampleStore::new(9).expect("sample store");
    let rec = recording(&sample, "rec", 0);
    rec.cover_to(Tick(END));
    let tracks = [rec.series_track, rec.state_track];
    let mut h = shown(sample, tracks, Tick(1_000 * MS));
    let t = timeline(&h);
    assert_eq!(cursor_at(t, tracks[0]), Some(CursorSample::NoData), "the cursor past the live edge reads no data");
    icons_hold_to(t, tracks[0], (0, END));
    icons_hold_to(t, tracks[1], (0, END));
    assert_eq!(bands(t, tracks[1]), [(100 * MS, 300 * MS), (300 * MS, END)], "the last state to the live edge");
    assert!(no_value(&pointed(&mut h, tracks[0], Tick(1_200 * MS))), "the pointer past the edge");
    h.state_mut().view.set_cursor(Some(Tick(END - RECORDING_PERIOD.0 / 2)));
    settle(&mut h, 8);
    assert_eq!(
        cursor_at(timeline(&h), tracks[0]),
        Some(CursorSample::Past(4_999)),
        "the newest sample held to the edge"
    );
    rec.close().expect("stopped");
}

/// Two runs of the same tracks with a gap between them, each put from its start on as a recorder puts it: the first
/// holds nothing in the gap, the second nothing past its end.
#[test]
fn between_two_runs_no_track_holds_a_value() {
    let sample = SampleStore::new(9).expect("sample store");
    let one = recording(&sample, "rec", 0);
    let tracks = [one.series_track, one.state_track];
    one.close().expect("stopped");
    let second = 1_000 * MS;
    let two = recording(&sample, "rec", second);
    assert_eq!([two.series_track, two.state_track], tracks, "the same tracks");
    two.close().expect("stopped");
    let mut h = shown(sample, tracks, Tick(750 * MS));
    let t = timeline(&h);
    assert_eq!(cursor_at(t, tracks[0]), Some(CursorSample::NoData), "the cursor in the gap reads no data");
    for track in tracks {
        let (with, _) = icon_values(t, track);
        let gap = with.iter().filter(|&&k| k > END && k < second).count();
        assert_eq!(gap, 0, "{track:?}: no icon holds in the gap: {with:?}");
        assert!(with.iter().all(|&k| k <= second + END), "{track:?}: no icon holds past the second run: {with:?}");
    }
    assert_eq!(
        bands(t, tracks[1]),
        [
            (100 * MS, 300 * MS),
            (300 * MS, END),
            (second + 100 * MS, second + 300 * MS),
            (second + 300 * MS, second + END)
        ],
        "each run's last state to its own end"
    );
    assert!(no_value(&pointed(&mut h, tracks[0], Tick(750 * MS))), "the pointer in the gap");
    assert!(no_value(&pointed(&mut h, tracks[0], Tick(1_750 * MS))), "the pointer past the second run");
}

/// The ticks of each stretch `track`'s lane marks not recording (TL-277).
fn unrecorded(t: &Timeline, track: TrackId) -> Vec<(i64, i64)> {
    t.unrecorded(track).iter().map(|m| (m.span.start().0, m.span.end().0)).collect()
}

/// Asserts that `got` starts within a period after a run's end `end` and ends at `to`.
fn from_end_to((got, end): ((i64, i64), i64), to: i64) {
    assert!((end..=end + RECORDING_PERIOD.0).contains(&got.0), "starts at the run's end {end}: {got:?}");
    assert_eq!(got.1, to, "ends where the next run starts or the project does, or at now");
}

/// The gap between two runs of a track and the time after the second, stopped, up to the project's end are marked not
/// recording on its series and its state lane alike; inside the runs nothing is.
#[test]
fn the_gap_between_two_runs_is_marked_not_recording() {
    let sample = SampleStore::short(9).expect("sample store");
    let one = recording(&sample, "rec", 0);
    let tracks = [one.series_track, one.state_track];
    one.close().expect("stopped");
    let second = 1_000 * MS;
    recording(&sample, "rec", second).close().expect("stopped");
    let mut h = shown(sample, tracks, Tick(750 * MS));
    for track in tracks {
        let marks = unrecorded(timeline(&h), track);
        let [gap, after] = marks.as_slice() else {
            panic!("{track:?}: the gap and the time after the second run: {marks:?}")
        };
        from_end_to((*gap, END), second);
        from_end_to((*after, second + END), PROJECT_END);
    }
    h.snapshot_options("not_recording", &SnapshotOptions::new().threshold(1.0).max_failed_pixels(60));
}

/// With every run stopped a lane marks not recording up to the project's end, never on to the host's now (TL-311).
#[test]
fn a_stopped_run_is_not_recording_up_to_the_projects_end() {
    let sample = SampleStore::short(9).expect("sample store");
    let rec = recording(&sample, "rec", 0);
    let tracks = [rec.series_track, rec.state_track];
    rec.close().expect("stopped");
    let mut h = shown(sample, tracks, Tick(250 * MS));
    h.state_mut().timeline.as_mut().expect("timeline").set_now(Some(Tick(9_000 * MS)));
    settle(&mut h, 8);
    for track in tracks {
        let marks = unrecorded(timeline(&h), track);
        let [after] = marks.as_slice() else {
            panic!("{track:?}: the time after the run: {marks:?}")
        };
        from_end_to((*after, END), PROJECT_END);
    }
}

/// A run being written records on: nothing past its live edge is marked not recording, however far now lies.
#[test]
fn a_live_run_is_never_marked_not_recording() {
    let sample = SampleStore::new(9).expect("sample store");
    let rec = recording(&sample, "rec", 0);
    rec.cover_to(Tick(END));
    let tracks = [rec.series_track, rec.state_track];
    let mut h = shown(sample, tracks, Tick(250 * MS));
    h.state_mut().timeline.as_mut().expect("timeline").set_now(Some(Tick(1_500 * MS)));
    settle(&mut h, 8);
    for track in tracks {
        assert_eq!(unrecorded(timeline(&h), track), [], "{track:?}: a live run marks nothing");
    }
    rec.close().expect("stopped");
}

/// The marks of `track`'s lane once the host's now is `now`, over 3 s from tick 0.
fn marks_at_now(sample: SampleStore, track: TrackId, now: i64) -> Vec<(i64, i64)> {
    let mut h = harness_of(over_seconds(state_of(sample), 3.0));
    until(&mut h, "the lane", |s| s.timeline.as_ref().is_some_and(|t| t.body(track).is_some()));
    h.state_mut().timeline.as_mut().expect("timeline").set_now(Some(Tick(now)));
    settle(&mut h, 8);
    unrecorded(timeline(&h), track)
}

/// A track stopped while its run goes on, put over the ticks it recorded, is marked not recording from where the put
/// ends up to now.
#[test]
fn a_track_stopped_inside_a_live_run_is_not_recording_from_its_stop() {
    let sample = SampleStore::short(9).expect("sample store");
    let mut live = sample.live_put_over("stopped", (0, END)).expect("a live run");
    live.push(100).expect("items");
    live.cover_to(Tick(1_000 * MS));
    let now = 2_500 * MS;
    assert_eq!(marks_at_now(sample, live.track, now), [(END, now)], "from the put's end to now");
}

/// A run being written with no put on its track records on past its newest item, however far now lies.
#[test]
fn a_live_track_without_a_put_is_never_marked_not_recording() {
    let sample = SampleStore::new(9).expect("sample store");
    let mut live = sample.live("unput").expect("a live run");
    live.push(100).expect("items");
    live.cover_to(Tick(END));
    assert_eq!(marks_at_now(sample, live.track, 1_500 * MS), [], "a live run marks nothing");
}

/// A stopped run on a clock of its own, mapped to the view's, is marked not recording before its first item and from its end, at
/// their ticks on the view's clock.
#[test]
fn a_stopped_run_on_another_clock_is_not_recording_around_it() {
    let sample = SampleStore::with_hosts(4).expect("sample store");
    let [a, _] = sample.hosts.expect("the hosts' tracks");
    let [(start, _), (_, end)] = STEPS_A;
    let now = 2_500 * MS;
    let marks = marks_at_now(sample, a, now);
    let [before, after] = marks.as_slice() else {
        panic!("before and after the run: {marks:?}")
    };
    assert_eq!((*before, after.0), ((0, start), end));
    assert!(after.1 > now, "on to the end of the store's own run, which goes on for minutes: {after:?}");
}

/// Layouts this test's process ran.
static LAYOUTS: AtomicUsize = AtomicUsize::new(0);

fn count_layout() {
    LAYOUTS.fetch_add(1, Ordering::Relaxed);
}

fn after_layout() {}

/// The host's now moving on lays nothing out again: the open end of the band past a stopped run follows it as each
/// frame paints.
#[test]
fn a_moving_now_lays_nothing_out_again() {
    let sample = SampleStore::short(9).expect("sample store");
    let rec = recording(&sample, "rec", 0);
    let track = rec.series_track;
    rec.close().expect("stopped");
    let mut live = sample.live("live").expect("a live run");
    live.push(100).expect("items");
    let counted = AroundLayout { before: count_layout, after: after_layout };
    let options = TimelineOptions { around_layout: Some(counted), ..TimelineOptions::default() };
    let mut h = harness_sized(over_seconds(state_of(sample), 4.0), options, SIZE);
    until(&mut h, "the lane", |s| s.timeline.as_ref().is_some_and(|t| t.body(track).is_some()));
    h.state_mut().timeline.as_mut().expect("timeline").set_now(Some(Tick(2_500 * MS)));
    settle(&mut h, 8);
    let laid = LAYOUTS.load(Ordering::Relaxed);
    let now = 3_000 * MS;
    h.state_mut().timeline.as_mut().expect("timeline").set_now(Some(Tick(now)));
    settle(&mut h, 8);
    assert_eq!(LAYOUTS.load(Ordering::Relaxed), laid, "a moving now lays nothing out");
    let marks = unrecorded(timeline(&h), track);
    let [after] = marks.as_slice() else {
        panic!("the time after the run: {marks:?}")
    };
    from_end_to((*after, END), now);
}

/// The harness over `sample` for 2 s from tick 0 with the lanes of `tracks` alone shown, the cursor at 350 ms.
fn only(sample: SampleStore, tracks: [TrackId; 2]) -> Harness<'static, State> {
    let others = sample.tracks;
    let mut state = over_seconds(state_of(sample), 2.0);
    for t in others {
        state.layout.lane_mut(t).hidden = true;
    }
    state.view.set_cursor(Some(Tick(350 * MS)));
    let mut h = harness_of(state);
    until(&mut h, "both lanes", |s| {
        s.timeline.as_ref().is_some_and(|t| tracks.iter().all(|&k| t.body(k).is_some()))
    });
    settle(&mut h, 8);
    h
}

/// A recording told to stop recorded until then, also where its tracks went quiet before (TL-277): the last sample
/// lies 200 ms before the stop, the last state longer. The marks start at the stop on both lanes, the state holds to it,
/// and the jump goes there too (TL-359).
#[test]
fn quiet_lanes_were_recorded_until_the_stop() {
    let sample = SampleStore::short(9).expect("sample store");
    let mut rec = sample.live_recording("rec", 0).expect("a recording");
    rec.push(3_000).expect("samples of 300 ms");
    rec.state(Tick(100 * MS), b"idle").expect("a state");
    let tracks = [rec.series_track, rec.state_track];
    sample.stop_recording(rec, Tick(END)).expect("stopped");
    let h = only(sample, tracks);
    for track in tracks {
        assert_eq!(unrecorded(timeline(&h), track), [(END, PROJECT_END)], "{track:?}: from the stop on");
    }
    assert_eq!(bands(timeline(&h), tracks[1]), [(100 * MS, END)], "the last state to the stop");
    assert_eq!(h.state().view.stretch_edge(true, EdgesOf::Together, None), Some(Tick(END)), "the jump goes there");
}

/// A run closed without a stop, its put open as a recorder that crashed leaves it, was recorded up to its last tick: the
/// marks, the jump and a play to a recording's end all go there (TL-359).
#[test]
fn an_open_put_ends_where_its_run_does() {
    let sample = SampleStore::short(9).expect("sample store");
    let rec = recording(&sample, "rec", 0);
    let tracks = [rec.series_track, rec.state_track];
    rec.close().expect("closed");
    let h = only(sample, tracks);
    let to = h.state().view.stretch_edge(true, EdgesOf::Together, None).expect("an end").0;
    for track in tracks {
        assert_eq!(unrecorded(timeline(&h), track), [(to, PROJECT_END)], "{track:?}: from where the jump goes");
    }
    assert!((END - RECORDING_PERIOD.0..=END).contains(&to), "the run's end: {to}");
}

/// Two recordings, one stopped while the other goes on: a click on the jumps and Shift+[ and Shift+] pass that stop,
/// a click with Shift and Ctrl+Shift+[ and ] go to it, and Ctrl+click on the jump back goes to the run's start (TL-359).
#[test]
fn a_jump_with_shift_stops_where_one_lane_does() {
    const STOP: i64 = 300 * MS;
    let sample = SampleStore::short(9).expect("sample store");
    let mut tracks = Vec::new();
    for (name, samples, end) in [("one", 3_000, STOP), ("other", SAMPLES, END)] {
        let mut rec = sample.live_recording(name, 0).expect("a recording");
        rec.push(samples).expect("samples");
        tracks.push(rec.series_track);
        sample.stop_recording(rec, Tick(end)).expect("stopped");
    }
    let mut h = only(sample, [tracks[0], tracks[1]]);
    let ctrl_shift = Modifiers::COMMAND | Modifiers::SHIFT;
    for (from, label, key, held, keys, to) in [
        (100 * MS, NEXT_LABEL, Key::CloseBracket, Modifiers::NONE, Modifiers::SHIFT, END),
        (100 * MS, NEXT_LABEL, Key::CloseBracket, Modifiers::SHIFT, ctrl_shift, STOP),
        (STOP, NEXT_LABEL, Key::CloseBracket, Modifiers::SHIFT, ctrl_shift, END),
        (END, BACK_LABEL, Key::OpenBracket, Modifiers::NONE, Modifiers::SHIFT, 0),
        (END, BACK_LABEL, Key::OpenBracket, Modifiers::SHIFT, ctrl_shift, STOP),
    ] {
        let mut goes = |act: &dyn Fn(&mut Harness<'static, State>), what: &str| {
            h.state_mut().view.set_cursor(Some(Tick(from)));
            settle(&mut h, 2);
            act(&mut h);
            settle(&mut h, 40);
            assert_eq!(h.state().view.cursor(), Some(Tick(to)), "{what} {label} with {held:?} from {from}");
        };
        goes(&|h| h.get_by_label(label).click_modifiers(held), "a click on");
        goes(&|h| h.key_press_modifiers(keys, key), "the key of");
    }
    h.state_mut().view.set_cursor(Some(Tick(END)));
    settle(&mut h, 2);
    h.get_by_label(BACK_LABEL).click_modifiers(Modifiers::COMMAND);
    settle(&mut h, 40);
    assert_eq!(h.state().view.cursor(), Some(Tick(0)), "at once at the run's start");
}
