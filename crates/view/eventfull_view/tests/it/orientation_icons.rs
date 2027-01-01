//! Orientations as icons (TL-389): the same tumble as series of three, four and nine channels, as items of a struct and as
//! three tracks draws the same turn; between two samples the shorter way round; what says no orientation is no turn; and
//! the axes drawn where a painter has no model.

use std::collections::BTreeMap;
use std::sync::Arc;

use eventfull_core::TrackId;
use eventfull_datagen::attitude as item;
use eventfull_orientation::{
    About, Axis, FormOwned, NamedPart, OrientationOwned, SourceOwned, TrackOrientationsOwned, Turn, path_of, recognise,
};
use eventfull_samples::attitude::{
    ANGLE_LABELS, ITEMS_LABEL, QUATERNION_LABEL, RATE_HZ, angles, items, items_def, quaternions, turn_at, write_attitude,
};
use eventfull_samples::series::{SeriesRun, floats_run};
use eventfull_samples::{StoredEvents, ns_clock};
use eventfull_store::{Store, StoreOptions};
use eventfull_time::{ClockKey, ClockMap, Tick};
use eventfull_view::Texts;
use eventfull_view::events::EventLayers;
use eventfull_view::icons::{
    FieldReads, IconLane, IconLaneInput, IconPainter, IconPoint, IconRecorder, IconRect, IconRenderer, IconShape, IconStates, IconStroke,
    IconStyle, IconTrack, OrientationIcon, Rgba, orientation_parts, paint_axes,
};
use eventfull_view::series::SeriesTrack;
use ww_tape::Element;

use crate::events::axis;

const S: i64 = 1_000_000_000;
const OWN: TrackId = TrackId(1);
/// Two turns nearer than this, in radians, are one: the numbers are stored as f32.
const NEAR: f64 = 1e-3;

fn style() -> IconStyle {
    IconStyle {
        colour: Rgba::rgb(0, 0, 200),
        value: Rgba::rgb(0, 0, 200),
        ink: Rgba::rgb(0, 0, 0),
        faint: Rgba::rgb(128, 128, 128),
        background: Rgba::rgb(255, 255, 255),
        // one colour: the axes are told apart without it
        axes: [Rgba::rgb(9, 9, 9); 3],
        line_px: 1.5,
        hairline_px: 1.0,
        at_cursor: false,
        beside: None,
    }
}

fn turn([w, x, y, z]: [f64; 4]) -> Turn {
    Turn { w, x, y, z }
}

fn channels(of: [u32; 4]) -> FormOwned {
    let [w, x, y, z] = of.map(SourceOwned::channel);
    FormOwned::Quaternion { w, x, y, z }
}

fn icon(form: FormOwned) -> Arc<OrientationIcon> {
    Arc::new(OrientationIcon::new(OrientationOwned::of(form), OWN, |_| None))
}

/// A series of `channels` channels at `rate_hz`.
fn series(label: &str, channels: usize, rate_hz: u32, values: &[f32]) -> (SeriesRun, SeriesTrack) {
    let run = floats_run(ns_clock().expect("a clock"), label, channels, rate_hz, values).expect("a run");
    let track = SeriesTrack::open(run.chain(), run.track()).expect("a series opens");
    (run, track)
}

/// The icon lane of the series over its first 10 s, drawn by `by`, the cursor's icon smooth where there is a cursor.
fn series_lane((run, track): &(SeriesRun, SeriesTrack), by: &Arc<OrientationIcon>, cursor: Option<i64>) -> IconLane {
    let a = axis(run.clock(), 0.0, 10.0, 800.0);
    let mut known = IconTrack::series(QUATERNION_LABEL, Element::F32, 1);
    known.inputs = by.inputs().iter().map(|_| IconTrack::default()).collect();
    let input = IconLaneInput {
        axis: &a,
        clock: run.clock(),
        map: None,
        across_px: 40.0,
        cursor: cursor.map(Tick),
        end: None,
        smooth: true,
        track: &known,
    };
    let mut lane = IconLane::default();
    lane.renderer = Some(by.clone());
    lane.layout_series(run.chain(), track, &input).expect("an icon lane");
    lane.take_note();
    lane
}

/// Each icon's tick and what it draws; none where the track holds nothing there.
fn drawn(lane: &IconLane) -> Vec<(i64, Vec<IconShape>)> {
    let renderer = lane.renderer.clone().expect("a renderer");
    let rect = IconRect::square([20.0, 20.0], 32.0);
    let one = |i: &eventfull_view::icons::Icon| {
        let mut r = IconRecorder::default();
        renderer.paint(&lane.track, &lane.value(i)?, (rect, &style()), &mut r);
        Some((i.tick.0, r.shapes))
    };
    lane.icons.iter().filter_map(one).collect()
}

/// The turn of the one model drawn.
fn modelled(shapes: &[IconShape]) -> Turn {
    match shapes {
        [IconShape::Model(_, turn, _)] => *turn,
        other => panic!("one model: {other:?}"),
    }
}

/// Every icon of `lane` stands as the tumble does at its tick; how many there are.
fn assert_tumbles(lane: &IconLane, what: &str) -> usize {
    let all = drawn(lane);
    for (t, shapes) in &all {
        let off = modelled(shapes).angle_to(turn(turn_at(*t)));
        assert!(off < NEAR, "{what} at {t}: {off} rad off");
    }
    assert_eq!(lane.note, None, "{what}: nothing is wrong");
    all.len()
}

/// The matrix of `q` by rows, worked out from its columns: where each axis goes.
fn matrix(q: [f64; 4]) -> [f32; 9] {
    let [x, y, z] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]].map(|a| turn(q).turned(a));
    [x[0], y[0], z[0], x[1], y[1], z[1], x[2], y[2], z[2]].map(|v| v as f32)
}

#[test]
fn series_of_three_four_and_nine_channels_draw_the_same_turns() {
    let four = series(QUATERNION_LABEL, 4, RATE_HZ, &quaternions());
    let icons = assert_tumbles(&series_lane(&four, &icon(channels([3, 0, 1, 2])), None), "xyzw");
    assert!(icons > 10, "{icons} icons");

    let nine: Vec<f32> = (0..1000).flat_map(|i| matrix(turn_at(i * S / 100))).collect();
    let nine = series("imu.matrix", 9, RATE_HZ, &nine);
    let form = FormOwned::Matrix { values: (0..9).map(SourceOwned::channel).collect() };
    assert_tumbles(&series_lane(&nine, &icon(form), None), "a matrix by rows");

    let [roll, pitch, yaw] = [0, 1, 2].map(angles);
    let three: Vec<f32> = roll.iter().zip(&pitch).zip(&yaw).flat_map(|((r, p), y)| [*r, *p, *y]).collect();
    let three = series("imu.angles", 3, RATE_HZ, &three);
    let values = (0..3).map(SourceOwned::channel).collect();
    assert_tumbles(&series_lane(&three, &icon(fixed_xyz(values)), None), "roll, pitch and yaw");
}

fn fixed_xyz(values: Vec<SourceOwned>) -> FormOwned {
    FormOwned::Angles {
        first: Axis::X,
        second: Axis::Y,
        third: Axis::Z,
        about: About::Fixed,
        unit: None,
        values,
    }
}

#[test]
fn a_struct_draws_what_the_series_draws() {
    let run = StoredEvents::new(ns_clock().expect("a clock"), ITEMS_LABEL, items().expect("items")).expect("a run");
    let bundles = BTreeMap::from([(item::HASH.to_vec(), Arc::<[u8]>::from(item::bundle()))]);
    let resolve = |_: &ww_version::FullVersionOwned| None;
    let def = items_def(1);
    let track = IconTrack { label: QUATERNION_LABEL.into(), ..IconTrack::of_def(&def) };
    let parts = orientation_parts(&def, &track, (&bundles, &resolve));
    let named: Vec<NamedPart> = parts.into_iter().map(|p| p.part).collect();
    let told = recognise(&named);
    assert_eq!(told.len(), 1, "q by its names, the array beside it by none: {told:?}");
    let by = Arc::new(OrientationIcon::new(told.first().expect("one").clone(), OWN, |_| None));

    let fields = FieldReads::new(&def, &bundles, by.fields(None), &resolve);
    let reads = run.reads().expect("reads");
    let clock = ns_clock().expect("a clock");
    let a = axis(&clock, 0.0, 10.0, 800.0);
    let input = IconLaneInput {
        axis: &a,
        clock: &clock,
        map: None,
        across_px: 40.0,
        cursor: None,
        end: None,
        smooth: false,
        track: &track,
    };
    let states = IconStates {
        look: &|_, _, out: &mut Texts| out.list_str(""),
        category: &|_| None,
        numbers: &|_, payload, out| fields.read(payload, out),
        unknown: &[],
    };
    let mut lane = IconLane::default();
    lane.renderer = Some(by);
    lane.layout_events(EventLayers::One(&reads), &input, states).expect("an icon lane");
    lane.take_note();
    assert!(assert_tumbles(&lane, "a struct") > 10);

    let series = series(QUATERNION_LABEL, 4, RATE_HZ, &quaternions());
    let series = drawn(&series_lane(&series, &icon(channels([3, 0, 1, 2])), None));
    let mut shared = 0;
    for (t, shapes) in drawn(&lane) {
        let Some((_, same)) = series.iter().find(|(at, _)| *at == t) else {
            continue;
        };
        let ([IconShape::Model(a, x, at)], [IconShape::Model(b, y, there)]) = (&shapes[..], &same[..]) else {
            panic!("a model each at {t}")
        };
        assert_eq!(at, there, "in one place");
        assert!(b.starts_with(a.trim_end_matches(".q")), "of one name: {a} and {b}");
        assert!(x.angle_to(*y) < 1e-6, "one turn at {t}");
        shared += 1;
    }
    assert!(shared > 5, "{shared} at one tick");
}

#[test]
fn three_tracks_are_one_orientation_through_their_clocks() {
    let [r, p, y] = ANGLE_LABELS;
    let [roll, pitch, yaw] = [(r, 0), (p, 1), (y, 2)].map(|(label, k)| series(label, 1, RATE_HZ, &angles(k)));
    let sources = [
        SourceOwned::channel(0),
        SourceOwned::channel(0).of(TrackId(2)),
        SourceOwned::channel(0).of(TrackId(3)),
    ];
    let by = icon(fixed_xyz(sources.to_vec()));
    assert_eq!(by.inputs().len(), 2, "the lane's own and two others");
    let mut lane = series_lane(&roll, &by, None);
    lane.read_input_series(0, (pitch.0.chain(), &pitch.1), (None, None, None)).expect("the pitch");
    lane.read_input_series(1, (yaw.0.chain(), &yaw.1), (None, None, None)).expect("the yaw");
    lane.take_note();
    assert!(assert_tumbles(&lane, "three tracks") > 10);

    // the yaw's clock runs 2 s behind: its tick at the lane's `t` is `t` + 2 s
    let ahead = ClockMap::offset(roll.0.clock().key(), ClockKey(77), Tick(0), Tick(2 * S));
    lane.read_input_series(1, (yaw.0.chain(), &yaw.1), (None, None, Some(&ahead))).expect("the yaw");
    let mut seen = 0;
    for icon in &lane.icons {
        let Some(value) = lane.value(icon) else { continue };
        let Some(got) = value.inputs.get(1) else {
            assert!(icon.tick.0 >= 8 * S, "its data ends at 10 s of its own clock: {}", icon.tick.0);
            continue;
        };
        assert_eq!(got.tick.0, icon.tick.0 + 2 * S);
        seen += 1;
    }
    assert!(seen > 5, "{seen} read through the map");
}

#[test]
fn a_change_of_sign_between_two_samples_turns_the_shorter_way() {
    // a quarter turn about Z, written with the other sign: the same turn
    let half = core::f32::consts::FRAC_1_SQRT_2;
    let run = series("sign", 4, 1, &[1.0, 0.0, 0.0, 0.0, -half, 0.0, 0.0, -half]);
    let by = icon(channels([0, 1, 2, 3]));
    let at = |cursor: i64| {
        let lane = series_lane(&run, &by, Some(cursor));
        let value = lane.at_cursor().and_then(|i| lane.value(i)).expect("a value at the cursor");
        by.pose(&value).expect("a turn").turn.angle_to(Turn::NONE).to_degrees()
    };
    assert!((at(S / 2) - 45.0).abs() < 0.01, "half the way: {}", at(S / 2));
    assert!((at(S / 4) - 22.5).abs() < 0.01, "a quarter: {}", at(S / 4));
    assert!((at(S) - 90.0).abs() < 0.01, "on the sample: {}", at(S));
    let lane = series_lane(&run, &by, Some(S / 2));
    assert!(
        lane.icons.iter().filter(|i| !i.at_cursor).filter_map(|i| lane.value(i)).all(|v| v.next.is_none()),
        "only the cursor's icon turns between samples"
    );
}

#[test]
fn numbers_that_are_no_turn_never_draw_the_thing_at_rest() {
    let nan = f32::NAN;
    // at 1 Hz: twice the length, none, zero, a good one
    let run = series("bad", 4, 1, &[2.0, 0.0, 0.0, 0.0, nan, nan, nan, nan, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0]);
    let lane = series_lane(&run, &icon(channels([0, 1, 2, 3])), None);
    let all = drawn(&lane);
    let at = |t: i64| &all.iter().find(|(at, _)| *at == t).unwrap_or_else(|| panic!("an icon at {t}")).1;
    assert!(
        matches!(&at(0)[..], [IconShape::Model(..), IconShape::Text(_, _, mark, _)] if mark == "!"),
        "a wrong length is drawn and marked: {:?}",
        at(0)
    );
    for t in [S, 2 * S] {
        assert!(matches!(at(t)[..], [IconShape::Line(..)]), "a dash at {t}: {:?}", at(t));
    }
    assert!(modelled(at(3 * S)).angle_to(Turn::NONE) < NEAR);
    assert!(all.iter().all(|(t, _)| *t < 5 * S), "nothing past the data: {}", all.len());
    let note = lane.note.expect("the wrong length is told");
    assert!(note.contains('2'), "with the length: {note}");
}

/// What the axes draw, without colours: lines, rings and filled heads.
#[derive(Default)]
struct Marks {
    lines: Vec<(IconPoint, IconPoint, f32)>,
    rings: usize,
    heads: Vec<Vec<IconPoint>>,
    discs: usize,
}

impl IconPainter for Marks {
    fn line(&mut self, from: IconPoint, to: IconPoint, stroke: IconStroke) {
        self.lines.push((from, to, stroke.width));
    }
    fn polyline(&mut self, _: &[IconPoint], _: bool, _: IconStroke) {}
    fn polygon(&mut self, points: &[IconPoint], _: Rgba) {
        self.heads.push(points.to_vec());
    }
    fn circle(&mut self, _: IconPoint, _: f32, fill: Option<Rgba>, _: Option<IconStroke>) {
        if fill.is_some() { self.discs += 1 } else { self.rings += 1 }
    }
    fn rect(&mut self, _: IconRect, _: f32, _: Option<Rgba>, _: Option<IconStroke>) {}
    fn text(&mut self, _: IconPoint, _: (f32, f32), _: &str, _: Rgba) {}
}

#[test]
fn a_painter_without_a_model_draws_axes_told_apart_at_24_points() {
    let rect = IconRect::square([12.0, 12.0], 24.0);
    let mut m = Marks::default();
    m.model("any", Turn::NONE, rect, &style());
    assert_eq!((m.heads.len(), m.rings, m.discs), (1, 1, 0), "an arrow for the nose, a ring for the left");
    let Some([nose, left, right]) = m.heads.first().map(Vec::as_slice) else {
        panic!("a head of three corners: {:?}", m.heads)
    };
    assert!(nose[0] > 12.0, "X to the right: {nose:?}");
    let base = (left[0] - right[0]).hypot(left[1] - right[1]);
    assert!(base >= 3.0, "a head to be seen, {base} points wide");
    let thickest = m.lines.iter().map(|l| l.2).fold(0.0, f32::max);
    assert!(
        m.lines.iter().filter(|l| l.2 >= thickest).count() == 1 && thickest >= 2.0,
        "one thick line, the nose's"
    );

    for of in Turn::right_angled() {
        let mut m = Marks::default();
        paint_axes(&mut m, of, rect, &style());
        let inside = |p: &IconPoint| p.iter().all(|v| (0.0..=24.0).contains(v));
        let points = m.lines.iter().flat_map(|l| [l.0, l.1]).chain(m.heads.iter().flatten().copied()).collect::<Vec<_>>();
        assert!(points.iter().all(inside), "within its square: {of:?} {points:?}");
        assert_eq!(m.heads.len() + m.discs, 1, "a nose: {of:?}");
    }
}

#[test]
fn a_recorder_keeps_the_model_its_turn_and_its_place() {
    let rect = IconRect::square([20.0, 20.0], 32.0);
    let of = Turn::about(Axis::Z, 1.0);
    let mut r = IconRecorder::default();
    r.model("probe", of, rect, &style());
    assert_eq!(r.shapes, [IconShape::Model("probe".into(), of, rect)]);
}

/// A project that says nothing of orientations opens as before; one that keeps a convention has it after it is closed and
/// opened, with the step that undoes it.
#[test]
fn a_convention_stays_with_the_project_and_its_undo_too() {
    let dir = tempfile::tempdir().expect("scratch");
    let open = || Store::open(&dir.path().join("body.wwt"), StoreOptions::deterministic()).expect("opens");
    let store = open();
    let tracks = write_attitude(&store).expect("the tumble");
    drop(store);
    let store = open();
    let path = path_of(tracks.quaternion);
    assert_eq!(store.path_value(&path), None, "nothing is kept unasked");
    let of = TrackOrientationsOwned::one(OrientationOwned::of(channels([3, 0, 1, 2])));
    store.edit_paths(vec![of.put(tracks.quaternion, None).expect("an edit")]).expect("kept");
    drop(store);

    let store = open();
    let read = store.path_value(&path).map(|v| TrackOrientationsOwned::read(&v).expect("reads"));
    assert_eq!(read, Some(of));
    store.undo().expect("undone");
    assert_eq!(store.path_value(&path), None, "one step takes it back");
    store.redo().expect("redone");
    assert!(store.path_value(&path).is_some());
}

/// A project an earlier release wrote opens with no convention, and takes one.
#[test]
fn a_project_of_an_earlier_release_takes_a_convention() {
    let written = concat!(env!("CARGO_MANIFEST_DIR"), "/../../store/eventfull_store/tests/fixtures/w4_8_backfill/p.wwt");
    let dir = tempfile::tempdir().expect("scratch");
    let file = dir.path().join("p.wwt");
    std::fs::copy(written, &file).expect("copied");
    let track = TrackId(7);
    let store = Store::open(&file, StoreOptions::deterministic()).expect("opens");
    assert_eq!(store.path_value(&path_of(track)), None);
    let of = TrackOrientationsOwned::one(OrientationOwned::of(channels([0, 1, 2, 3])));
    store.edit_paths(vec![of.put(track, None).expect("an edit")]).expect("kept");
    drop(store);
    let store = Store::open(&file, StoreOptions::deterministic()).expect("opens again");
    let read = store.path_value(&path_of(track)).map(|v| TrackOrientationsOwned::read(&v).expect("reads"));
    assert_eq!(read, Some(of));
}
