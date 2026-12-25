//! Tests of the phosphor's light: where the time goes, what fades, and that the frames drawn never change it.

use eventfull_time::Tick;
use exact_units::Nanos;

use super::{Beam, BeamInput, BeamSegment, Decay, EPOCH_DECAYS, TraceChange, clipped};
use crate::xy::{Trace, TraceView, XyPath, XyTransform, YAxis};

/// A view of 200 x 200 points, a world unit a point.
fn view() -> TraceView {
    TraceView {
        transform: XyTransform::new([0.0, 0.0], 1.0, YAxis::Down).expect("finite"),
        size_px: [200.0, 200.0],
        step_px: 0.5,
        points_max: 16_384,
    }
}

fn path(samples: &[(i64, f64, f64)]) -> XyPath {
    let mut p = XyPath::new(false);
    for (t, x, y) in samples {
        p.push(Tick(*t), *x, *y, None).expect("ascending");
    }
    p
}

fn update(beam: &mut Beam, path: &XyPath, (decay, now): (Decay, Option<i64>), change: TraceChange) {
    let mut trace = Trace::default();
    path.trace(&view(), 0..path.len(), &mut trace);
    let now = now.map(Tick);
    beam.update(&BeamInput { path, trace: &trace, change, view: &view(), decay, now });
}

fn lit(path: &XyPath, decay: Decay, now: Option<i64>) -> Beam {
    let mut beam = Beam::default();
    update(&mut beam, path, (decay, now), TraceChange::Whole);
    beam
}

fn total(beam: &Beam) -> f64 {
    beam.segments().iter().map(|s| f64::from(s.total())).sum()
}

/// Decay times of 100 ticks.
fn decay_100() -> Decay {
    Decay { ticks: Some(100.0) }
}

/// A stroke along y = 0 at one point a tick, then one of the same length at ten ticks a point.
fn fast_then_slow() -> XyPath {
    path(&[(0, -50.0, 0.0), (50, 0.0, 0.0), (550, 50.0, 0.0)])
}

#[test]
fn a_slower_stroke_is_brighter_by_its_time() {
    let beam = lit(&fast_then_slow(), Decay::NEVER, None);
    let per_px: Vec<f32> = beam.segments().iter().map(|s| s.total() / s.length_px()).collect();
    assert_eq!(per_px, [1.0, 10.0]);
}

/// The trace leaves out the samples of a rest: their time stays where the beam rested, not on the hop after it.
#[test]
fn a_rest_keeps_its_light_where_the_beam_rested() {
    let mut samples: Vec<(i64, f64, f64)> = (0..100).map(|k| (k, 0.0, 0.0)).collect();
    samples.push((100, 80.0, 0.0));
    let beam = lit(&path(&samples), Decay::NEVER, None);
    let [rest, hop] = beam.segments() else {
        panic!("a rest and a hop: {:?}", beam.segments())
    };
    assert_eq!((rest.length_px(), rest.total()), (0.0, 99.0));
    assert_eq!((hop.length_px(), hop.total()), (80.0, 1.0));
}

#[test]
fn light_falls_to_a_tenth_in_the_persistence() {
    let decay = Decay::new(Some(Nanos::new(1_000_000)), 1e9);
    assert!((decay.left_after(1e6) - 0.1).abs() < 1e-12);
    assert_eq!(Decay::new(None, 1e9).left_after(1e12), 1.0, "for ever");
    assert!(Decay::new(Some(Nanos::new(0)), 1e9).left_after(1.0).is_finite());
}

/// A stroke that takes many decay times keeps the integral of its decay, most of it at its end.
#[test]
fn a_long_stroke_keeps_the_light_of_its_last_decay_times() {
    let p = path(&[(0, -50.0, 0.0), (10_000, 50.0, 0.0)]);
    let beam = lit(&p, decay_100(), None);
    let left = Decay { ticks: Some(100.0) }.left_after((10_000 - 10_000 / 400 * 400) as f64);
    assert!((total(&beam) * left - 100.0).abs() < 0.05, "a decay time of light is left: {}", total(&beam) * left);
    let first = beam.segments().first().expect("lit");
    assert!(first.from[0] > 35.0, "what faded is not drawn: {first:?}");
}

#[test]
fn light_that_fades_shows_nothing_after_the_time_shown() {
    let p = fast_then_slow();
    assert_eq!(lit(&p, decay_100(), Some(50)).segments().len(), 1, "the first stroke");
    assert_eq!(lit(&p, decay_100(), Some(-1)).segments(), []);
    let whole = lit(&p, Decay::NEVER, None);
    let at_start = lit(&p, Decay::NEVER, Some(-1));
    assert_eq!(whole.segments(), at_start.segments(), "for ever shows the whole path");
}

#[test]
fn light_fades_after_the_path_ends() {
    let p = path(&[(0, -50.0, 0.0), (10, 50.0, 0.0)]);
    // both within the epoch from 0
    let (fresh, old) = (lit(&p, decay_100(), Some(10)), lit(&p, decay_100(), Some(210)));
    assert_eq!(fresh.segments(), old.segments());
    let ratio = f64::from(old.gain() / fresh.gain());
    assert!((ratio - (-2.0_f64).exp()).abs() < 1e-6, "two decay times: {ratio}");
}

/// A path shown at the last frame's time only, or at many times on the way there, has the same light.
#[test]
fn the_frames_on_the_way_change_nothing() {
    let samples: Vec<(i64, f64, f64)> = (0..2000).map(|k| (k, (k as f64 * 0.05).sin() * 80.0, (k as f64 * 0.031).cos() * 80.0)).collect();
    let p = path(&samples);
    for decay in [Decay::NEVER, decay_100()] {
        let mut stepped = Beam::default();
        update(&mut stepped, &p, (decay, Some(0)), TraceChange::Whole);
        for now in (0..=1990).step_by(7).chain([1500, 1990]) {
            update(&mut stepped, &p, (decay, Some(now)), TraceChange::Kept);
        }
        let once = lit(&p, decay, Some(1990));
        assert_eq!(stepped.segments(), once.segments());
        assert_eq!((stepped.gain(), stepped.light_unit()), (once.gain(), once.light_unit()));
    }
}

/// Going on within an epoch only adds, and a still view adds nothing.
#[test]
fn a_view_going_on_only_adds() {
    let samples: Vec<(i64, f64, f64)> = (0..300).map(|k| (k, k as f64 * 0.6 - 90.0, 0.0)).collect();
    let p = path(&samples);
    let mut beam = lit(&p, decay_100(), Some(100));
    let (version, before) = (beam.version(), beam.segments().to_vec());
    update(&mut beam, &p, (decay_100(), Some(100)), TraceChange::Kept);
    assert_eq!((beam.version(), beam.segments()), (version, before.as_slice()));
    update(&mut beam, &p, (decay_100(), Some(200)), TraceChange::Kept);
    assert_eq!(beam.version(), version);
    assert!(beam.segments().len() > before.len());
    assert!(beam.segments().starts_with(&before));
    update(&mut beam, &p, (decay_100(), Some(150)), TraceChange::Kept);
    assert_eq!(beam.version(), version + 1, "back in time begins again");
    let next = (EPOCH_DECAYS * 100.0) as i64;
    update(&mut beam, &p, (decay_100(), Some(next)), TraceChange::Kept);
    assert_eq!(beam.version(), version + 2, "so does the next epoch");
}

/// The exposure puts the median light at 1, so the zoom, the sample rate and the length do not dim a path.
#[test]
fn the_exposure_follows_the_light() {
    let stroke = |ticks: i64| path(&[(0, -90.0, 0.0), (ticks, 90.0, 0.0)]);
    let middle = |b: &Beam| {
        let s = b.segments().first().expect("lit");
        let peak = s.total() / s.length_px() / (super::SPOT_SIGMA_PX * core::f32::consts::TAU.sqrt());
        peak / b.light_unit() * b.gain()
    };
    for ticks in [1, 1000, 1_000_000_000_000] {
        let beam = lit(&stroke(ticks), Decay::NEVER, None);
        assert!((middle(&beam) - 1.0).abs() < 1e-3, "{ticks} ticks: {}", middle(&beam));
        assert!((1.0 / 17.0..17.0).contains(&beam.gain()), "light stays near its unit: {}", beam.gain());
    }
}

#[test]
fn a_segment_is_cut_at_the_view_with_its_share_of_the_light() {
    let s = BeamSegment { from: [-300.0, 0.0], to: [100.0, 0.0], light: [4.0, 8.0] };
    let c = clipped(&s, [100.0, 100.0]).expect("crosses the view");
    assert_eq!((c.from, c.to), ([-100.0, 0.0], [100.0, 0.0]));
    assert_eq!(c.light, [3.0, 4.0], "half the length: half the light");
    let past = BeamSegment { from: [-300.0, 150.0], to: [300.0, 150.0], light: [1.0, 1.0] };
    assert_eq!(clipped(&past, [100.0, 100.0]), None);
    let corner = BeamSegment { from: [90.0, -150.0], to: [150.0, -90.0], light: [1.0, 1.0] };
    assert_eq!(clipped(&corner, [100.0, 100.0]), None, "past the corner");
}
