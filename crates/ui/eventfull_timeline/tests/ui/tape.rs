//! The lanes end where the project does (TL-311): its span over runs, clocks and a recording, and what is drawn past
//! its ends, in both orientations.

use egui::{Color32, Rect};
use egui_kittest::Harness;
use eventfull_core::TrackId;
use eventfull_samples::store::{PHASE_END, RECORDING_PERIOD, SampleStore};
use eventfull_time::{AxisAnchor, FloatSecs, Tick};
use eventfull_timeline::surface::Body;
use eventfull_timeline::theme::Colors;
use eventfull_view::tape::Tape;
use eventfull_view::{Orientation, ViewState, Window};

use crate::widget::{State, harness_of, settle, state_of};

const MS: i64 = 1_000_000;

/// The harness over `sample`, `len` seconds shown from `from`.
fn shown(sample: SampleStore, (from, len): (f64, f64), o: Orientation) -> Harness<'static, State> {
    let mut state = state_of(sample);
    let clock = eventfull_samples::ns_clock().expect("clock");
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(from), FloatSecs::of(len)).expect("window");
    state.view = ViewState::new(clock, window).expect("view");
    state.layout.arrangement.orientation = o;
    let mut h = harness_of(state);
    settle(&mut h, 12);
    h
}

fn tape(h: &Harness<'_, State>) -> Tape {
    h.state().timeline.as_ref().and_then(|t| t.tape()).expect("the project holds something")
}

fn tape_of(sample: SampleStore) -> Tape {
    tape(&shown(sample, (-1.0, 8.0), Orientation::Horizontal))
}

/// A recording of half a second from tick `from`, stopped.
fn record(sample: &SampleStore, from: i64) {
    let mut rec = sample.live_recording("rec", from).expect("a recording");
    rec.push(5_000).expect("samples");
    rec.close().expect("stopped");
}

#[test]
fn a_project_spans_its_first_run_to_its_last() {
    let one = tape_of(SampleStore::short(9).expect("sample store"));
    let last = PHASE_END.0 - RECORDING_PERIOD.0;
    assert_eq!((one.to, one.live), (Tick(last + 1), false), "past its last sample");
    let sample = SampleStore::short(9).expect("sample store");
    record(&sample, -500 * MS);
    record(&sample, 4_000 * MS);
    let all = tape_of(sample);
    assert_eq!(all, Tape { from: Tick(-500 * MS), to: Tick(4_500 * MS), live: false }, "the gaps lie inside it");
}

/// An imported file counts at its place on the view's clock, taken through its clock's map.
#[test]
fn an_imported_file_stretches_the_project() {
    let sample = SampleStore::short(9).expect("sample store");
    sample.imported_sound("import", Tick(1_000 * MS), 25_000).expect("imported");
    let to = tape_of(sample).to.0;
    assert!((to - 3_500 * MS).abs() <= MS, "2.5 s of sound from 1 s: {to}");
}

/// While a run is written the project has no end of its own; once it stops, the project ends where that run did.
#[test]
fn a_recording_keeps_the_end_open_until_it_stops() {
    let sample = SampleStore::short(9).expect("sample store");
    let mut rec = sample.live_recording("rec", 3_000 * MS).expect("a recording");
    rec.push(5_000).expect("samples");
    let mut h = shown(sample, (-1.0, 8.0), Orientation::Horizontal);
    assert!(tape(&h).live, "recording");
    rec.close().expect("stopped");
    settle(&mut h, 12);
    assert_eq!((tape(&h).to, tape(&h).live), (Tick(3_500 * MS), false), "stopped");
}

/// The pixels of `track`'s lane over `part` of its length, a point inside the lane's edges.
fn pixels(h: &mut Harness<'_, State>, track: TrackId, (part, o): ((f32, f32), Orientation)) -> Vec<Color32> {
    let rect = h.state().timeline.as_ref().and_then(|t| t.lane_rect(track)).expect("the lane on screen");
    let across = rect.shrink(2.0);
    let (a, b) = (rect.lerp_inside(egui::vec2(part.0, part.0)), rect.lerp_inside(egui::vec2(part.1, part.1)));
    let part = match o {
        Orientation::Horizontal => Rect::from_x_y_ranges(a.x..=b.x, across.y_range()),
        Orientation::Vertical => Rect::from_x_y_ranges(across.x_range(), a.y..=b.y),
    };
    let part = part.intersect(h.ctx.content_rect());
    let ppp = h.ctx.pixels_per_point();
    let img = h.render().expect("render with wgpu (software renderer is fine)");
    let (x, y) = ((part * ppp).x_range(), (part * ppp).y_range());
    let xs = x.min.ceil() as u32..x.max.floor() as u32;
    let row = |y: u32| xs.clone().map(move |x| (x, y));
    let at = |(x, y)| {
        let p = img.get_pixel(x, y).0;
        Color32::from_rgb(p[0], p[1], p[2])
    };
    (y.min.ceil() as u32..y.max.floor() as u32).flat_map(row).map(at).collect()
}

/// Past the torn edges a lane shows the outside alone: no band, no lane, no label of an item near the end.
/// The teeth, 3 points deep, are left out.
#[test]
fn nothing_but_the_outside_lies_past_the_projects_ends() {
    for o in [Orientation::Horizontal, Orientation::Vertical] {
        let sample = SampleStore::short(9).expect("sample store");
        let tracks = sample.tracks;
        let mut h = shown(sample, (-1.0, 4.0), o);
        for track in tracks {
            for part in [(0.0, 0.24), (0.76, 1.0)] {
                let px = pixels(&mut h, track, (part, o));
                let other = px.iter().filter(|c| **c != Colors::LIGHT.outside).count();
                assert!(!px.is_empty() && other == 0, "{o:?} {track:?} {part:?}: {other} of {} pixels", px.len());
            }
            let inside = pixels(&mut h, track, ((0.3, 0.7), o));
            assert!(!inside.contains(&Colors::LIGHT.outside), "{o:?} {track:?}: the project itself");
        }
    }
}

/// The label of the project's last items stops at the tear: seen from far, with the end in the window's middle, they lie
/// closer to it than their label is long.
#[test]
fn a_label_at_the_projects_end_stops_at_the_tear() {
    const LEN_S: f64 = 60.0;
    for o in [Orientation::Horizontal, Orientation::Vertical] {
        let sample = SampleStore::short(9).expect("sample store");
        let frames = sample.tracks[0];
        let mut h = shown(sample, (2.0 - LEN_S / 2.0, LEN_S), o);
        let t = h.state().timeline.as_ref().expect("timeline");
        let Some(Body::Events(lane)) = t.body(frames) else {
            panic!("the frames laid out")
        };
        let rect = t.lane_rect(frames).expect("the lane on screen");
        let length = if o == Orientation::Horizontal {
            rect.width()
        } else {
            rect.height()
        };
        let middle = f64::from(length) / 2.0;
        assert!(lane.labels.iter().any(|l| l.reach.1 > middle + 6.0), "{o:?}: a label laid out past {middle}");
        // past the teeth
        let px = pixels(&mut h, frames, ((0.5 + 4.0 / length, 1.0), o));
        let other = px.iter().filter(|c| **c != Colors::LIGHT.outside).count();
        assert!(!px.is_empty() && other == 0, "{o:?}: {other} of {} pixels", px.len());
    }
}

/// A lane on a clock without a map to the view's has no place in the project, so it draws no end.
#[test]
fn a_lane_without_a_map_draws_no_end() {
    let sample = SampleStore::with_device_clock(9).expect("sample store");
    let (host, device) = (sample.tracks[0], sample.device.expect("the device's track"));
    let mut h = shown(sample, (-100.0, 200.0), Orientation::Horizontal);
    let ends = ((0.0, 0.2), Orientation::Horizontal);
    assert!(pixels(&mut h, host, ends).contains(&Colors::LIGHT.outside), "a lane on the view's clock ends");
    assert!(!pixels(&mut h, device, ends).contains(&Colors::LIGHT.outside), "the device's lane does not");
}
