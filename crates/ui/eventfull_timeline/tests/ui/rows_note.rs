//! Tracks of a table's rows in the widget (DATA-2): no lane, and one line that says so while a layout names any.

use egui::Rect;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use eventfull_core::TrackId;
use eventfull_samples::store::SampleStore;
use eventfull_store::describe::track_def_id;
use eventfull_store::{CloseAs, RunOptions, SeriesChain};
use eventfull_time::{Clock, ClockKey, Tick};
use eventfull_view::Orientation;
use eventfull_view::lanes::ROWS_NOT_TIME;
use exact_units::Ratio64;
use ww_tape::{ClockNum, TrackDefOwned, TrackKindOwned, TrackNum};

use crate::widget::{State, harness_of, settle, state};

/// The columns of the table.
const COLUMNS: [&str; 2] = ["bench.gain", "bench.ripple"];

/// Writes a table of [COLUMNS], five rows, into the project and shows it: the newest run.
fn write_table(sample: &SampleStore) -> [TrackId; 2] {
    let store = &sample.store;
    let mut record = store.run_record(sample.run).expect("a record");
    (record.producer.git_sha, record.inputs, record.covers) = ("a table".to_owned(), Vec::new(), None);
    let described = store.described(sample.run).expect("the definitions");
    let phase = described.track_by_id(sample.tracks[2]).expect("the phase");
    let mut w = store.begin_run(&record, RunOptions::deterministic()).expect("a run");
    let clock = w.add_clock(&Clock::places(ClockKey(0x0de5), "rows".to_owned())).expect("the clock of the rows");
    let mut number = 0;
    let ids = COLUMNS.map(|name| {
        number += 1;
        let like = phase.clone();
        let TrackKindOwned::Series(mut grid) = like.kind else {
            panic!("the phase is a series")
        };
        grid.period = Ratio64::ONE;
        grid.summaries = None;
        let def = TrackDefOwned {
            number: TrackNum::new(number),
            key: ww_tape::track_key(0xabc, &[ww_tape::Segment::Name(name)]),
            clock: ClockNum::new(clock),
            dimensions: Vec::new(),
            label: name.to_owned(),
            kind: TrackKindOwned::Series(grid),
            relations: Vec::new(),
            ..like
        };
        let mut cells = w.add_series_track(&def, Tick(0), None, SeriesChain::Shared).expect("a column");
        cells.push_samples(&[1_i16, 2, 3, 4, 5]).expect("its cells");
        track_def_id(&def)
    });
    let run = w.id();
    w.close(CloseAs::Closed).expect("closes");
    drop(w);
    store.set_current(run).expect("shown");
    ids
}

fn head(h: &Harness<'_, State>, lane: TrackId) -> Option<Rect> {
    h.state().timeline.as_ref().and_then(|t| t.head_rect(lane))
}

/// How many times the sentence is on screen.
fn said(h: &Harness<'_, State>) -> usize {
    h.query_all_by_label_contains(ROWS_NOT_TIME).count()
}

/// Lets a layout just set reach the lanes, then waits for them to stand.
fn stand(h: &mut Harness<'_, State>) {
    h.run_steps(3);
    settle(h, 8);
}

/// A table nobody put in the layout is not spoken of; one named says so once, by its name, the lanes where they stood.
#[test]
fn a_layout_that_names_a_table_says_so_once_and_keeps_its_lanes() {
    let st = state(3);
    let [gain, ripple] = write_table(&st.sample);
    let mut h = harness_of(st);
    settle(&mut h, 8);
    let tracks = h.state().sample.tracks;
    let stood = tracks.map(|t| head(&h, t).expect("a recording has its lane").top());
    assert_eq!(said(&h), 0, "the layout names no table");
    assert_eq!((head(&h, gain), head(&h, ripple)), (None, None), "rows get no lane");

    h.state_mut().layout.lane_mut(gain).pinned = true;
    stand(&mut h);
    assert_eq!(said(&h), 1);
    let line = h.get_by_label(&format!("bench.gain: {ROWS_NOT_TIME}")).rect();
    let ends = tracks.map(|t| head(&h, t).expect("still a lane").bottom());
    assert!(ends.iter().all(|end| line.top() >= end - 1.0), "under the last head: {line:?} after {ends:?}");
    assert!(head(&h, gain).is_none(), "pinned or not, rows get no lane");
    let now = tracks.map(|t| head(&h, t).expect("still a lane").top());
    let first = |tops: [f32; 3]| tops.into_iter().fold(f32::INFINITY, f32::min);
    assert!((first(now) - first(stood)).abs() < 0.01, "the first lane stays: {now:?} after {stood:?}");
    let order = |tops: [f32; 3]| {
        let mut lanes = [0, 1, 2];
        lanes.sort_by(|a, b| tops[*a].total_cmp(&tops[*b]));
        lanes
    };
    assert_eq!(order(now), order(stood), "the lanes keep their order");

    h.state_mut().layout.lanes.retain(|l| l.track != gain);
    stand(&mut h);
    assert_eq!(said(&h), 0, "gone with the name");
}

/// More than one is one line still, which a click opens to their names; it leaves the hidden lanes their own line.
#[test]
fn many_columns_are_one_line_that_lists_them() {
    let mut st = state(3);
    let columns = write_table(&st.sample);
    for c in columns {
        st.layout.lane_mut(c);
    }
    let frames = st.sample.tracks[0];
    st.layout.lane_mut(frames).hidden = true;
    let mut h = harness_of(st);
    settle(&mut h, 8);
    assert_eq!(said(&h), 1);
    let label = format!("2 tracks: {ROWS_NOT_TIME}");
    let (line, hidden) = (h.get_by_label(&label).rect(), h.get_by_label("1 hidden track").rect());
    assert!(hidden.top() >= line.bottom() - 1.0, "one after the other: {line:?} {hidden:?}");
    assert!(COLUMNS.iter().all(|c| h.query_by_label(c).is_none()), "folded");
    h.get_by_label(&label).click();
    stand(&mut h);
    assert!(COLUMNS.iter().all(|c| h.query_by_label(c).is_some()), "each by its name");
}

/// With time down the line stands beside the heads.
#[test]
fn with_time_down_the_line_stands_beside_the_heads() {
    let mut st = state(3);
    let [gain, _] = write_table(&st.sample);
    st.layout.lane_mut(gain);
    st.layout.arrangement.orientation = Orientation::Vertical;
    let mut h = harness_of(st);
    settle(&mut h, 8);
    let line = h.get_by_label(&format!("bench.gain: {ROWS_NOT_TIME}")).rect();
    let ends = h.state().sample.tracks.map(|t| head(&h, t).expect("a lane").right());
    assert!(ends.iter().all(|end| line.left() >= end - 1.0), "after the last head: {line:?} after {ends:?}");
}

/// A column asked for alone shows no lane and says why, though the layout does not name it.
#[test]
fn a_column_alone_says_why_nothing_shows() {
    let st = state(3);
    let [gain, _] = write_table(&st.sample);
    let mut h = harness_of(st);
    settle(&mut h, 8);
    h.state_mut().timeline.as_mut().expect("drawn").set_alone(Some(gain.into()));
    settle(&mut h, 8);
    assert!(h.query_by_label(&format!("bench.gain: {ROWS_NOT_TIME}")).is_some());
    let tracks = h.state().sample.tracks;
    assert!(tracks.iter().all(|t| head(&h, *t).is_none()), "and no other lane");
}
