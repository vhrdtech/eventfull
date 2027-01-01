//! Icon lanes (TL-162): icons at multiples of a 1-2-5 step that a pan keeps in place, each holding its track's value at
//! its tick, the icon nearest the cursor showing the cursor's value; renderers registered by label and type over the
//! defaults; the lane's form saved; a renderer's other tracks read at each icon's tick; a pose's box from x and y.

use std::sync::{Arc, OnceLock};

use eventfull_core::TrackId;
use eventfull_samples::series::{SeriesRun, floats_run};
use eventfull_samples::{EventsRun, Item, events_run, ns_clock};
use eventfull_time::{Tick, TickSpan};
use eventfull_view::decode::{Decoders, ItemType};
use eventfull_view::events::{CountScale, EventLayers, GroupGlyph, ItemTime, value_category};
use eventfull_view::icons::{
    AngleIcon, DefaultIcon, ICON_GAP_PX, IconInputs, IconKey, IconLane, IconLaneInput, IconPainter, IconRecorder, IconRect, IconRenderer,
    IconShape, IconStates, IconStyle, IconTrack, IconValue, LaneForm, PointIcon, Rgba, step_ticks,
};
use eventfull_view::packets::{LaneLook, RowRule};
use eventfull_view::series::{Channels, CursorReadout, DigitsFrom, NumberWidth, RangeRule, SeriesTrack, ValueScale};
use eventfull_view::{LaneDef, LayoutOwned, Texts, TimeAxis};
use shrink_wrap::prelude::*;
use ww_tape::Element;

use crate::events::axis;

const S: i64 = 1_000_000_000;
/// Samples a second of the counting run: a period of 3⅓ ms, so multiples of a round step fall between samples.
const RATE_HZ: u32 = 300;
/// Samples of the counting run: 10 s.
const SAMPLES: usize = 3000;
/// The last sample's index: [SAMPLES] less one.
const LAST: i64 = 2999;
/// The lane's thickness across: icons 32 points a side.
const ACROSS_PX: f64 = 40.0;

/// A series whose sample `i` holds `i`.
fn counting() -> &'static (SeriesRun, SeriesTrack) {
    static RUN: OnceLock<(SeriesRun, SeriesTrack)> = OnceLock::new();
    RUN.get_or_init(|| {
        let values: Vec<f32> = (0..SAMPLES).map(|i| i as f32).collect();
        let run = floats_run(ns_clock().expect("a clock"), "count", 1, RATE_HZ, &values).expect("the counting run");
        let track = SeriesTrack::open(run.chain(), run.track()).expect("a series opens");
        (run, track)
    })
}

/// The tick of sample `i` of the counting run.
fn sample_tick(i: i64) -> i64 {
    (i * S).div_euclid(i64::from(RATE_HZ))
}

/// The index of the last sample of the counting run at or before tick `t`.
fn held_index(t: i64) -> i64 {
    // sample i lies at i * S / RATE_HZ, rounded: the last at or before t
    let mut i = (t * i64::from(RATE_HZ)).div_euclid(S);
    while sample_tick(i + 1) <= t {
        i += 1;
    }
    while sample_tick(i) > t {
        i -= 1;
    }
    i
}

/// The icon lane of `track` over `axis`, the cursor and the run's end as given.
fn series_lane(track: &SeriesTrack, axis: &TimeAxis, (cursor, end): (Option<i64>, Option<i64>)) -> IconLane {
    let (run, _) = counting();
    let input = IconLaneInput {
        axis,
        clock: run.clock(),
        map: None,
        across_px: ACROSS_PX,
        cursor: cursor.map(Tick),
        end: end.map(Tick),
        smooth: false,
        track: &IconTrack::states("count"),
    };
    let mut lane = IconLane::default();
    lane.layout_series(run.chain(), track, &input).expect("an icon lane");
    lane
}

/// Each icon's tick and the first value it shows.
fn values(lane: &IconLane) -> Vec<(i64, Option<f64>)> {
    lane.icons
        .iter()
        .map(|i| (i.tick.0, lane.value(i).and_then(|v| v.values.first().copied())))
        .collect()
}

/// The step is the least of 1, 2 or 5 times a power of ten ticks that leaves an icon and its gap of room, and every
/// icon sits on a multiple of it, from one centred before the window's start to one after its end.
#[test]
fn icons_sit_on_multiples_of_a_one_two_five_step() {
    let (run, track) = counting();
    let a = axis(run.clock(), 1.03, 10.0, 1000.0);
    let lane = series_lane(track, &a, (None, None));
    // 36 points at 10 ms a point: 360 ms, so 500 ms
    assert_eq!(step_ticks(&a, run.clock(), 32.0 + ICON_GAP_PX), Some(S / 2));
    assert_eq!((lane.step, lane.side_px), (S / 2, ACROSS_PX - 2.0 * ICON_GAP_PX));
    let ticks: Vec<i64> = lane.icons.iter().map(|i| i.tick.0).collect();
    assert!(ticks.iter().all(|t| t % (S / 2) == 0), "{ticks:?}");
    assert_eq!((ticks.first(), ticks.last()), (Some(&S), Some(&(11 * S + S / 2))), "one past each end");
    assert!(ticks.iter().zip(ticks.iter().skip(1)).all(|(a, b)| b - a == S / 2), "every step");
    let zoomed = series_lane(track, &axis(run.clock(), 1.0, 0.1, 1000.0), (None, None));
    assert_eq!(zoomed.step, 5_000_000, "3.6 ms between icons: 5 ms");
}

/// A pan keeps every icon on its tick with its value, moved along by the pan; only the icons at the ends change.
#[test]
fn a_pan_keeps_every_icon_on_its_tick_and_value() {
    let (run, track) = counting();
    let before = series_lane(track, &axis(run.clock(), 2.0, 4.0, 800.0), (None, None));
    let after = series_lane(track, &axis(run.clock(), 2.37, 4.0, 800.0), (None, None));
    assert_eq!(before.step, after.step, "a pan keeps the step");
    let mut shared = 0;
    for icon in &after.icons {
        let Some(was) = before.icons.iter().find(|i| i.tick == icon.tick) else {
            continue;
        };
        shared += 1;
        let moved = was.along - icon.along;
        assert!((moved - 0.37 / 4.0 * 800.0).abs() < 1e-6, "{} moved {moved} points", icon.tick.0);
        assert_eq!(before.value(was).map(|v| v.values.to_vec()), after.value(icon).map(|v| v.values.to_vec()));
    }
    assert!(shared >= after.icons.len() - 2, "{shared} of {} kept", after.icons.len());
}

/// Each icon holds the last sample at or before its tick, between samples too; past the run's last sample and its
/// period there is none, unless the run's end holds it further.
#[test]
fn each_icon_holds_the_last_sample_at_or_before_its_tick() {
    let (run, track) = counting();
    let lane = series_lane(track, &axis(run.clock(), 0.0, 12.0, 600.0), (None, None));
    assert_eq!(lane.step, S, "one icon a second");
    for (t, v) in values(&lane) {
        let last = sample_tick(LAST);
        let expected = (t >= 0 && t <= last).then(|| held_index(t) as f64);
        assert_eq!(v, expected, "at {t}");
    }
    let held = series_lane(track, &axis(run.clock(), 0.0, 120.0, 600.0), (None, Some(105 * S)));
    let at = |t: i64| values(&held).into_iter().find(|(tick, _)| *tick == t).map(|(_, v)| v);
    assert_eq!(at(100 * S), Some(Some((SAMPLES - 1) as f64)), "held to the run's end");
    assert_eq!(at(110 * S), Some(None), "past it, none");
    let icon = held.icons.iter().find(|i| i.tick.0 == 100 * S).expect("an icon at 100 s");
    assert_eq!(held.value(icon).map(|v| v.held.0), Some(sample_tick(LAST)), "the held sample's tick");
}

/// A frame pinned to a live edge reads no sample past it: icons past the edge show none, those before it hold the
/// last sample up to it.
#[test]
fn icons_stop_at_the_frames_live_edge() {
    let (run, track) = counting();
    let edge = 5 * S + S / 3;
    let mut pinned = track.clone();
    pinned.hold_to(Some(edge));
    let lane = series_lane(&pinned, &axis(run.clock(), 0.0, 12.0, 600.0), (None, Some(edge)));
    for (t, v) in values(&lane) {
        let expected = (0..=edge).contains(&t).then(|| held_index(t.min(edge)) as f64);
        assert_eq!(v, expected, "at {t}");
    }
}

/// The icon nearest the cursor shows the value at the cursor itself, and only that one.
#[test]
fn the_icon_nearest_the_cursor_shows_the_value_there() {
    let (run, track) = counting();
    let cursor = 3 * S + S / 4 + 7;
    let lane = series_lane(track, &axis(run.clock(), 0.0, 12.0, 600.0), (Some(cursor), None));
    let marked: Vec<i64> = lane.icons.iter().filter(|i| i.at_cursor).map(|i| i.tick.0).collect();
    assert_eq!(marked, [3 * S], "the nearest multiple of the step");
    let icon = lane.at_cursor().expect("an icon at the cursor");
    let v = lane.value(icon).expect("a value at the cursor");
    assert_eq!((v.tick.0, v.values), (cursor, &[held_index(cursor) as f64][..]));
    assert_eq!(v.held.0, sample_tick(held_index(cursor)));
    let late = series_lane(track, &axis(run.clock(), 0.0, 12.0, 600.0), (Some(3 * S + S / 2), None));
    assert_eq!(late.at_cursor().map(|i| i.tick.0), Some(4 * S), "halfway rounds to the later");
}

/// The modes of a state track: a at 0, b at 1 s, c at 2.5 s, d at 4 s; the run ends at 6 s.
fn modes() -> &'static EventsRun {
    static RUN: OnceLock<EventsRun> = OnceLock::new();
    RUN.get_or_init(|| {
        let items = [(0, "alpha"), (S, "beta"), (5 * S / 2, "gamma"), (4 * S, "delta")].map(|(t, m)| Item {
            start: Tick(t),
            end: Tick(t),
            flags: 0,
            payload: m.as_bytes().to_vec(),
        });
        events_run(ns_clock().expect("a clock"), "mode", items).expect("the modes' run")
    })
}

/// Each icon of a state track shows the state at its tick: its shortest label, its bytes and their colour, to the
/// run's end.
#[test]
fn a_state_icon_shows_the_state_at_its_tick() {
    let run = modes();
    let reads = run.reads().expect("reads");
    let look = |o: u64, _: u32, out: &mut Texts| {
        reads
            .with_payload(o, |p| {
                let mode = String::from_utf8_lossy(p);
                out.list_fmt(format_args!("mode {mode}"));
                out.list_str(&mode);
            })
            .expect("a payload");
    };
    let a = axis(run.clock(), 0.0, 8.0, 400.0);
    let input = IconLaneInput {
        axis: &a,
        clock: run.clock(),
        map: None,
        across_px: 24.0,
        cursor: None,
        end: Some(Tick(6 * S)),
        smooth: false,
        track: &IconTrack::states("mode"),
    };
    let mut lane = IconLane::default();
    let states = IconStates {
        look: &look,
        category: &|_| None,
        numbers: &|_, _, _| {},
        unknown: &[],
    };
    lane.layout_states(EventLayers::One(&reads), &input, states).expect("an icon lane of states");
    assert_eq!(lane.step, S / 2);
    let shown: Vec<(i64, Option<&str>)> = lane.icons.iter().map(|i| (i.tick.0, lane.value(i).and_then(|v| v.label))).collect();
    let expected = |t: i64| match t {
        t if !(0..=6 * S).contains(&t) => None,
        t if t < S => Some("alpha"),
        t if t < 5 * S / 2 => Some("beta"),
        t if t < 4 * S => Some("gamma"),
        _ => Some("delta"),
    };
    for (t, label) in shown {
        assert_eq!(label, expected(t), "at {t}");
    }
    let icon = lane.icons.iter().find(|i| i.tick.0 == 3 * S).expect("an icon at 3 s");
    let v = lane.value(icon).expect("a state");
    assert_eq!((v.held.0, v.payload, v.category), (5 * S / 2, &b"gamma"[..], Some(value_category(b"gamma"))));
}

/// A renderer that draws nothing, by name.
struct Named(&'static str);

impl IconRenderer for Named {
    fn name(&self) -> &str {
        self.0
    }

    fn paint(&self, _: &IconTrack, _: &IconValue<'_>, _: (IconRect, &IconStyle), _: &mut dyn IconPainter) {}
}

/// A track takes the renderer registered for its label, else for its type, else the default of what it holds.
#[test]
fn a_registered_renderer_wins_by_label_then_by_type() {
    let ty = ItemType::new("robot", "DriveMode");
    let mut heading = IconTrack::series("physics.heading", Element::F32, 1);
    heading.unit = "rad".into();
    let mut mode = IconTrack::states("drive.mode");
    mode.item = Some(ty.clone());
    let mut d = Decoders::default();
    assert_eq!((d.icon_renderer(&heading).name(), d.icon_renderer(&mode).name()), ("angle", "state"));
    d.register_icons(IconKey::Type(ty.clone()), Arc::new(Named("mode by type")));
    d.register_icons(IconKey::Label("physics.heading".to_owned()), Arc::new(Named("heading")));
    assert_eq!((d.icon_renderer(&heading).name(), d.icon_renderer(&mode).name()), ("heading", "mode by type"));
    d.register_icons(IconKey::Label("drive.mode".to_owned()), Arc::new(Named("mode by label")));
    assert_eq!(d.icon_renderer(&mode).name(), "mode by label", "a label wins over a type");
    let mut other = IconTrack::states("other.mode");
    other.item = Some(ty);
    assert_eq!(d.icon_renderer(&other).name(), "mode by type");
}

/// Plain numbers have no icon that says anything of them (TL-341) until one is registered, by label or by type.
#[test]
fn plain_numbers_fit_an_icon_only_once_one_is_registered() {
    let ty = ItemType::new("robot", "Level");
    let level = IconTrack {
        item: Some(ty.clone()),
        ..IconTrack::series("tank.level", Element::I16, 1)
    };
    let heading = IconTrack {
        unit: "rad".into(),
        ..IconTrack::series("physics.heading", Element::F32, 1)
    };
    let mut d = Decoders::default();
    assert!(!d.icons_fit(&level), "a gauge alone");
    let bits = IconTrack::series("t", Element::Bool, 4);
    assert!(d.icons_fit(&heading) && d.icons_fit(&bits) && d.icons_fit(&IconTrack::states("drive.mode")));
    d.register_icons(IconKey::Label("tank.level".to_owned()), Arc::new(Named("by label")));
    assert!(d.icons_fit(&level));
    let mut d = Decoders::default();
    d.register_icons(IconKey::Type(ty), Arc::new(Named("by type")));
    assert!(d.icons_fit(&level));
}

/// The defaults by what a track holds: states, bits, an angle by its unit or wrap, a pose and a point by their
/// channels' names, anything else a gauge.
#[test]
fn a_track_takes_a_default_by_what_it_holds() {
    let series = |element, channels, unit: &str, names: &[&str]| IconTrack {
        unit: unit.into(),
        names: names.iter().map(|n| (*n).to_owned()).collect(),
        ..IconTrack::series("t", element, channels)
    };
    let f = Element::F32;
    let cases = [
        (IconTrack::states("s"), DefaultIcon::State),
        (series(Element::Bool, 3, "", &[]), DefaultIcon::Flags),
        (series(f, 1, "rad", &[]), DefaultIcon::Angle),
        (series(f, 1, "°", &[]), DefaultIcon::Angle),
        (series(f, 1, "deg", &[]), DefaultIcon::Angle),
        (series(f, 1, "m", &[]), DefaultIcon::Gauge),
        (
            IconTrack {
                wrap: Some(eventfull_view::series::Wrap::PlusMinusPi),
                ..series(f, 1, "", &[])
            },
            DefaultIcon::Angle,
        ),
        (series(f, 3, "m", &["pose.x", "pose.y", "pose.heading"]), DefaultIcon::Pose),
        (series(f, 3, "m/s²", &["x", "y", "z"]), DefaultIcon::Gauge),
        (series(f, 2, "m", &["X", "Y"]), DefaultIcon::Point),
        (series(f, 2, "m", &[]), DefaultIcon::Point),
        (series(f, 2, "m", &["left", "right"]), DefaultIcon::Gauge),
    ];
    for (track, expected) in cases {
        assert_eq!(DefaultIcon::of(&track), expected, "{track:?}");
    }
}

/// The angle icon reads its value in its unit: a quarter turn in degrees and in radians points the same way, up,
/// with zero to the right; a compass points zero up.
#[test]
fn the_angle_icon_reads_its_unit() {
    let style = IconStyle {
        colour: Rgba::rgb(0, 0, 200),
        value: Rgba::rgb(0, 0, 200),
        ink: Rgba::rgb(0, 0, 0),
        faint: Rgba::rgb(128, 128, 128),
        background: Rgba::rgb(255, 255, 255),
        axes: [Rgba::rgb(200, 0, 0), Rgba::rgb(0, 160, 0), Rgba::rgb(0, 0, 200)],
        line_px: 2.0,
        hairline_px: 1.0,
        at_cursor: false,
        beside: None,
    };
    let rect = IconRect::square([50.0, 50.0], 40.0);
    let needle = |icon: AngleIcon, unit: &str, v: f64| {
        let mut track = IconTrack::series("a", Element::F32, 1);
        track.unit = unit.into();
        let values = [v];
        let value = IconValue {
            tick: Tick(0),
            held: Tick(0),
            values: &values,
            next: None,
            label: None,
            category: None,
            payload: &[],
            inputs: IconInputs::default(),
        };
        let mut r = IconRecorder::default();
        icon.paint(&track, &value, (rect, &style), &mut r);
        r.shapes
            .iter()
            .find_map(|s| match s {
                IconShape::Line(from, to, stroke) if stroke.colour == style.value => Some([to[0] - from[0], to[1] - from[1]]),
                _ => None,
            })
            .expect("a needle")
    };
    let up = |d: [f32; 2]| d[0].abs() < 1e-4 && d[1] < -1.0;
    assert!(up(needle(AngleIcon::default(), "°", 90.0)), "{:?}", needle(AngleIcon::default(), "°", 90.0));
    assert!(up(needle(AngleIcon::default(), "rad", core::f64::consts::FRAC_PI_2)));
    assert!(up(needle(AngleIcon { compass: true }, "rad", 0.0)), "a compass's zero is up");
    let right = needle(AngleIcon::default(), "rad", 0.0);
    assert!(right[0] > 1.0 && right[1].abs() < 1e-4, "{right:?}");
}

/// [LaneDef] as w3.1 first saved it, with its colour and before its form.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq))]
struct LaneDefColour {
    track: TrackId,
    across_px: Option<u16>,
    hidden: bool,
    pinned: bool,
    detach: bool,
    channels: Channels,
    glyph: GroupGlyph,
    range: RangeRule,
    scale: CountScale,
    values: ValueScale,
    look: LaneLook,
    rows: RowRule,
    time: ItemTime,
    down_px: Option<u16>,
    digits: Option<u8>,
    digits_from: DigitsFrom,
    cursor_readout: CursorReadout,
    width: NumberWidth,
    colour: Option<eventfull_view::colour::LaneColour>,
}

/// A lane's form round-trips; a lane saved before it reads as drawn by its kind, and a lane of icons reads there as
/// the same lane without its form.
#[test]
fn the_lane_form_is_saved_and_reads_across_its_version() {
    let mut icons = LaneDef::new(TrackId(4));
    icons.form = LaneForm::Icons;
    let bytes = icons.to_ww_bytes_owned().expect("encodes");
    assert_eq!(LaneDef::from_ww_bytes_owned(&bytes).expect("reads"), icons);
    let before = LaneDefColour::from_ww_bytes_owned(&bytes).expect("reads without the form");
    assert_eq!(before.track, TrackId(4));
    let back = LaneDef::from_ww_bytes_owned(&before.to_ww_bytes_owned().expect("encodes")).expect("reads");
    assert_eq!((back.form, LaneDef::new(TrackId(4)).form), (LaneForm::Auto, LaneForm::Auto), "drawn by its kind");
    let mut layout = LayoutOwned::new("icons");
    layout.lane_mut(TrackId(4)).form = LaneForm::Icons;
    let back = LayoutOwned::from_ww_bytes_owned(&layout.to_ww_bytes_owned().expect("encodes")).expect("decodes");
    assert_eq!(back.lane(TrackId(4)).map(|d| d.form), Some(LaneForm::Icons));
}

/// A lane drawn as icons and data keeps its form and its icon row's size (TL-186); a new lane sets no size.
#[test]
fn a_pair_and_its_icon_row_are_saved() {
    let mut pair = LaneDef::new(TrackId(4));
    assert_eq!(pair.icons_px, None, "the widget's default size");
    pair.form = LaneForm::IconsAndData;
    pair.icons_px = Some(40);
    let bytes = pair.to_ww_bytes_owned().expect("encodes");
    assert_eq!(LaneDef::from_ww_bytes_owned(&bytes).expect("reads"), pair);
    let mut layout = LayoutOwned::new("pair");
    *layout.lane_mut(TrackId(4)) = pair;
    let back = LayoutOwned::from_ww_bytes_owned(&layout.to_ww_bytes_owned().expect("encodes")).expect("decodes");
    assert_eq!(back.lane(TrackId(4)).map(|d| (d.form, d.icons_px)), Some((LaneForm::IconsAndData, Some(40))));
    let named: Vec<(&str, bool)> = [LaneForm::Auto, LaneForm::Icons, LaneForm::IconsAndData]
        .iter()
        .map(|f| (f.name(), f.icons()))
        .collect();
    assert_eq!(named, [("as its kind", false), ("icons", true), ("icons and data", true)]);
}

/// The position's rate and the heading's, samples a second: apart, so each input holds its own sample.
const POSITION_HZ: u32 = 50;
const HEADING_HZ: u32 = 300;

/// A robot's position, x and y on a circle 0.5 across once in 10 s at [POSITION_HZ], and its heading, sample `i`
/// holding `i` thousandths of a radian at [HEADING_HZ]: two tracks of one clock, 10 s each.
fn robot() -> &'static ((SeriesRun, SeriesTrack), (SeriesRun, SeriesTrack)) {
    static RUNS: OnceLock<((SeriesRun, SeriesTrack), (SeriesRun, SeriesTrack))> = OnceLock::new();
    RUNS.get_or_init(|| {
        let clock = ns_clock().expect("a clock");
        let position: Vec<f32> = (0..POSITION_HZ * 10)
            .flat_map(|i| {
                let a = core::f32::consts::TAU * i as f32 / (POSITION_HZ * 10) as f32;
                [0.5 * a.cos(), 0.5 * a.sin()]
            })
            .collect();
        let heading: Vec<f32> = (0..HEADING_HZ * 10).map(|i| i as f32 / 1000.0).collect();
        let open = |run: SeriesRun| {
            let track = SeriesTrack::open(run.chain(), run.track()).expect("a series opens");
            (run, track)
        };
        let p = floats_run(clock.clone(), "physics.position", 2, POSITION_HZ, &position).expect("the position");
        let h = floats_run(clock, "physics.heading", 1, HEADING_HZ, &heading).expect("the heading");
        (open(p), open(h))
    })
}

/// A pose of two tracks: the position's lane reads the heading at each icon's tick, the cursor's icon at the cursor,
/// each held to the heading's own live edge; the pose renderer draws its heading from it.
#[test]
fn a_renderer_reads_its_other_tracks_at_each_icons_tick() {
    let ((position, ptrack), (heading, htrack)) = robot();
    let mut decoders = Decoders::default();
    let pose = Arc::new(PointIcon::pose_of(IconKey::Label("physics.heading".to_owned())));
    decoders.register_icons(IconKey::Label("physics.position".to_owned()), pose.clone());
    let mut track = IconTrack::series("physics.position", Element::F32, 2);
    track.names = vec!["x".to_owned(), "y".to_owned()];
    let renderer = Arc::clone(decoders.icon_renderer(&track));
    assert_eq!(renderer.inputs(), [IconKey::Label("physics.heading".to_owned())], "the heading, by label");
    let mut input_track = IconTrack::series("physics.heading", Element::F32, 1);
    input_track.unit = "rad".into();
    assert!(renderer.inputs().first().is_some_and(|k| input_track.is(k)));
    track.inputs = vec![input_track];
    let a = axis(position.clock(), 0.0, 10.0, 600.0);
    let cursor = 3 * S + S / 7;
    let input = IconLaneInput {
        axis: &a,
        clock: position.clock(),
        map: None,
        across_px: ACROSS_PX,
        cursor: Some(Tick(cursor)),
        end: None,
        smooth: false,
        track: &track,
    };
    let mut lane = IconLane::default();
    lane.layout_series(position.chain(), ptrack, &input).expect("the position's lane");
    // the heading's run ends, for the frame, at 5 s: its track held to that edge, as the frame pins it
    let edge = 5 * S;
    let mut held = htrack.clone();
    held.hold_to(Some(edge));
    lane.read_input_series(0, (heading.chain(), &held), (Some(Tick(cursor)), Some(Tick(edge)), None))
        .expect("the heading");
    assert_eq!(lane.track.inputs.first().map(IconTrack::channels), Some(1));
    let heading_at = |t: i64| {
        let mut i = (t * i64::from(HEADING_HZ)).div_euclid(S);
        while (i + 1) * S / i64::from(HEADING_HZ) <= t {
            i += 1;
        }
        while i * S / i64::from(HEADING_HZ) > t {
            i -= 1;
        }
        i as f64 / 1000.0
    };
    let mut seen = 0;
    for icon in &lane.icons {
        let Some(v) = lane.value(icon) else { continue };
        let at = if icon.at_cursor { cursor } else { icon.tick.0 };
        assert_eq!(v.tick.0, at);
        assert_eq!(v.values.len(), 2, "x and y at {at}");
        let h = v.inputs.get(0).map(|h| h.values.to_vec());
        if at > edge {
            assert_eq!(h, None, "past the heading's edge at {at}");
            continue;
        }
        let want = heading_at(at);
        let got = h.as_ref().and_then(|h| h.first().copied()).expect("a heading");
        assert!((got - want).abs() < 1e-6, "at {at}: {got} for {want}");
        seen += 1;
        let mut r = IconRecorder::default();
        let style = IconStyle {
            colour: Rgba::rgb(0, 0, 200),
            value: Rgba::rgb(0, 0, 200),
            ink: Rgba::rgb(0, 0, 0),
            faint: Rgba::rgb(128, 128, 128),
            background: Rgba::rgb(255, 255, 255),
            axes: [Rgba::rgb(200, 0, 0), Rgba::rgb(0, 160, 0), Rgba::rgb(0, 0, 200)],
            line_px: 2.0,
            hairline_px: 1.0,
            at_cursor: false,
            beside: None,
        };
        renderer.paint(&lane.track, &v, (IconRect::square([20.0, 20.0], 32.0), &style), &mut r);
        assert!(r.shapes.iter().any(|s| matches!(s, IconShape::Line(..))), "a heading tick at {at}");
    }
    assert!(seen > 3, "headings read: {seen}");
    let c = lane.at_cursor().and_then(|i| lane.value(i)).expect("the cursor's icon");
    assert_eq!(c.inputs.get(0).map(|h| h.tick.0), Some(cursor), "read at the cursor");
}

/// A pose's box spans its x and y channels, never its heading's wider values; a range the host declares wins.
#[test]
fn a_poses_box_spans_its_x_and_y_only() {
    let ((position, _), (heading, _)) = robot();
    let _ = heading;
    let pose: Vec<f32> = (0..500)
        .flat_map(|i| {
            let a = core::f32::consts::TAU * i as f32 / 500.0;
            [0.5 * a.cos(), 0.5 * a.sin(), a - core::f32::consts::PI]
        })
        .collect();
    let run = floats_run(position.clock().clone(), "robot.pose", 3, 50, &pose).expect("a pose");
    let st = SeriesTrack::open(run.chain(), run.track()).expect("a series opens");
    let mut track = IconTrack::series("robot.pose", Element::F32, 3);
    track.names = ["x", "y", "heading"].map(str::to_owned).to_vec();
    assert_eq!(track.xy(), Some([0, 1]));
    assert_eq!(DefaultIcon::of(&track), DefaultIcon::Pose);
    let a = axis(run.clock(), 0.0, 10.0, 600.0);
    let lay = |track: &IconTrack| {
        let input = IconLaneInput {
            axis: &a,
            clock: run.clock(),
            map: None,
            across_px: ACROSS_PX,
            cursor: None,
            end: None,
            smooth: false,
            track,
        };
        let mut lane = IconLane::default();
        lane.layout_series(run.chain(), &st, &input).expect("a pose lane");
        lane.track.range.expect("a range")
    };
    let (lo, hi) = lay(&track);
    assert!((lo + 0.5).abs() < 1e-3 && (hi - 0.5).abs() < 1e-3, "x and y only: {lo} to {hi}");
    let whole = st.axis(ValueScale::Linear).range;
    assert!(whole.hi.value() > 3.0, "the heading widens the track's own range: {}", whole.hi.value());
    track.range = Some((-2.0, 2.0));
    assert_eq!(lay(&track), (-2.0, 2.0), "declared, it wins");
}

/// An icon of a state track over two runs with a gap shows a state only within the run that wrote it: none in the
/// gap, none in run 2's ticks before its first state, run 2's to its stretch's end past an earlier end the lane is
/// given; the cursor in the gap reads no state.
#[test]
fn a_state_icon_in_a_gap_between_runs_shows_nothing() {
    let (s, t) = crate::states::two_runs();
    let owned = crate::event_layers::owners(&t);
    let runs = crate::event_layers::held(&s, &owned);
    let layers = crate::states::layers_of(&t, &owned, &runs);
    let layers = EventLayers::from(&layers);
    let look = |o: u64, _: u32, out: &mut Texts| {
        layers.with_payload(o, |p| out.list_str(&String::from_utf8_lossy(p))).expect("a payload");
    };
    let clock = ns_clock().expect("a clock");
    let a = axis(&clock, 0.0, 6.0, 300.0);
    let input = IconLaneInput {
        axis: &a,
        clock: &clock,
        map: None,
        across_px: 24.0,
        cursor: Some(Tick(5 * S / 2)),
        end: Some(Tick(2 * S)),
        smooth: false,
        track: &IconTrack::states("mode"),
    };
    // a gap of the track's own inside run 2's last state
    let unknown = [TickSpan::new(Tick(17 * S / 4), Tick(19 * S / 4)).expect("ordered")];
    let mut lane = IconLane::default();
    let states = IconStates {
        look: &look,
        category: &|_| None,
        numbers: &|_, _, _| {},
        unknown: &unknown,
    };
    lane.layout_states(layers, &input, states).expect("an icon lane of states");
    let expected = |t: i64| match t {
        t if (0..S).contains(&t) => Some("a"),
        t if (S..2 * S).contains(&t) => Some("b"),
        t if (7 * S / 2..4 * S).contains(&t) => Some("b"),
        t if (17 * S / 4..19 * S / 4).contains(&t) => None,
        t if (4 * S..5 * S).contains(&t) => Some("c"),
        _ => None,
    };
    let shown: Vec<(i64, Option<&str>)> = lane.icons.iter().map(|i| (i.tick.0, lane.value(i).and_then(|v| v.label))).collect();
    assert!(shown.iter().any(|(t, _)| (2 * S..7 * S / 2).contains(t)), "icons in the gap: {shown:?}");
    assert!(
        shown.iter().any(|(t, _)| (17 * S / 4..19 * S / 4).contains(t)),
        "icons in the track's own gap: {shown:?}"
    );
    for (t, label) in shown {
        assert_eq!(label, expected(t), "at {t}");
    }
}
