//! Tests of the phosphor's light: where the time goes, what fades, and that the frames drawn never change it.

use eventfull_time::Tick;
use exact_units::Nanos;

use super::{Beam, BeamInput, BeamSegment, CHUNK_SAMPLES, Decay, EPOCH_DECAYS, clipped};
use crate::xy::{TraceView, XyPath, XyTransform, YAxis};

/// The samples of 20 chunks.
const CHUNKS_20: i64 = 20 * 4096;
const _: () = assert!(CHUNK_SAMPLES == 4096, "[CHUNKS_20] follows it");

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

fn update(beam: &mut Beam, path: &XyPath, (decay, now): (Decay, Option<i64>), samples_max: usize) {
    let now = now.map(Tick);
    let (from, to) = (0, path.len());
    beam.update(&BeamInput {
        path,
        from,
        to,
        view: &view(),
        decay,
        now,
        kept: true,
        samples_max,
    });
}

fn lit(path: &XyPath, decay: Decay, now: Option<i64>) -> Beam {
    let mut beam = Beam::default();
    update(&mut beam, path, (decay, now), usize::MAX);
    beam
}

fn total(beam: &Beam) -> f64 {
    beam.segments().iter().map(|s| f64::from(s.total())).sum()
}

/// What a renderer keeps of a beam: the light in cells of 10 points, faded and added to as the beam says.
#[derive(Default)]
struct Screen {
    version: u64,
    added: u64,
    faded: f64,
    cells: Vec<f64>,
}

impl Screen {
    fn take(&mut self, beam: &Beam) {
        if self.version != beam.version() {
            *self = Self {
                version: beam.version(),
                cells: vec![0.0; 24 * 24],
                ..Self::default()
            };
        }
        let left = (self.faded - beam.faded()).exp();
        self.cells.iter_mut().for_each(|c| *c *= left);
        self.faded = beam.faded();
        self.added += beam.segments().len() as u64;
        assert_eq!(self.added, beam.added(), "every segment handed over once");
        for s in beam.segments() {
            for k in 0..64 {
                let m = (k as f32 + 0.5) / 64.0;
                let cell = |a: f32, b: f32| ((a + (b - a) * m + 120.0) / 10.0) as usize;
                let light = f64::from(s.light[0] + (s.light[1] - s.light[0]) * m) / 64.0;
                let at = cell(s.from[1], s.to[1]) * 24 + cell(s.from[0], s.to[0]);
                *self.cells.get_mut(at).expect("on the screen") += light;
            }
        }
    }

    /// The light shown, as `beam`'s gain has it.
    fn shown(&self, beam: &Beam) -> Vec<f64> {
        let gain = f64::from(beam.gain()) / f64::from(beam.light_unit());
        self.cells.iter().map(|c| c * gain).collect()
    }
}

/// The screen after one update that lights all of `path`, and its beam.
fn screen(path: &XyPath, decay: Decay, now: Option<i64>) -> Vec<f64> {
    let (beam, mut screen) = (lit(path, decay, now), Screen::default());
    screen.take(&beam);
    screen.shown(&beam)
}

/// `a` and `b` show the same picture: each cell within a hundredth of the brightest.
fn assert_same(a: &[f64], b: &[f64], what: &str) {
    let most = a.iter().copied().fold(0.0, f64::max);
    assert!(most > 0.0, "{what}: something shows");
    for (i, (a, b)) in a.iter().zip(b).enumerate() {
        assert!((a - b).abs() <= most * 0.01, "{what}: cell {i} shows {a} and {b}, the brightest {most}");
    }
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

fn figure(n: i64) -> XyPath {
    path(
        &(0..n)
            .map(|k| (k, (k as f64 * 0.05).sin() * 80.0, (k as f64 * 0.031).cos() * 80.0))
            .collect::<Vec<_>>(),
    )
}

/// A path shown at the last frame's time only, or at many times on the way there, back and through epochs, has the
/// same light.
#[test]
fn the_frames_on_the_way_change_nothing() {
    let p = figure(2000);
    for decay in [Decay::NEVER, decay_100()] {
        let (mut beam, mut stepped) = (Beam::default(), Screen::default());
        for now in (0..=1990).step_by(7).chain([1500, 1990]) {
            update(&mut beam, &p, (decay, Some(now)), usize::MAX);
            stepped.take(&beam);
        }
        assert_same(&screen(&p, decay, Some(1990)), &stepped.shown(&beam), "stepped");
    }
}

/// Playing on adds the new strokes alone, through epochs too, and a still view adds nothing.
#[test]
fn a_view_going_on_only_adds() {
    let samples: Vec<(i64, f64, f64)> = (0..3000).map(|k| (k, (k % 300) as f64 * 0.6 - 90.0, 0.0)).collect();
    let p = path(&samples);
    let mut beam = lit(&p, decay_100(), Some(100));
    let version = beam.version();
    update(&mut beam, &p, (decay_100(), Some(100)), usize::MAX);
    assert_eq!((beam.version(), beam.segments().len()), (version, 0), "a still view");
    let epoch = (EPOCH_DECAYS * 100.0) as i64;
    for now in (120..epoch * 5).step_by(20) {
        update(&mut beam, &p, (decay_100(), Some(now)), usize::MAX);
        assert!((1..=45).contains(&beam.segments().len()), "20 samples more at {now}: {}", beam.segments().len());
    }
    assert_eq!((beam.version(), beam.faded()), (version, EPOCH_DECAYS * 4.0));
    update(&mut beam, &p, (decay_100(), Some(1500)), usize::MAX);
    assert_eq!(beam.version(), version + 1, "back in time begins again");
}

/// A path longer than an update lights shows its newest part first, and then the same light as one lit at once: every
/// stroke of it, once (TL-374).
#[test]
fn a_long_path_is_lit_over_several_updates_newest_first() {
    let n = CHUNKS_20 + 77;
    let p = figure(n);
    // a window of 9 decay times of 5000 ticks, and the whole path
    for (decay, now) in [(Decay { ticks: Some(5000.0) }, Some(n - 9)), (Decay::NEVER, None)] {
        let (mut beam, mut stepped) = (Beam::default(), Screen::default());
        let (mut updates, mut done) = (0, 0.0);
        loop {
            update(&mut beam, &p, (decay, now), 10_000);
            stepped.take(&beam);
            updates += 1;
            assert!(beam.segments().len() < 40_000, "a bounded update: {}", beam.segments().len());
            assert!(beam.done() > done, "goes on: {}", beam.done());
            done = beam.done();
            if updates == 1 {
                let last = p.point(now.unwrap_or(n - 1) as usize).expect("a sample");
                let near = |s: &BeamSegment| (f64::from(s.to[0]) - last[0]).hypot(f64::from(s.to[1]) - last[1]) < 1.0;
                assert!(beam.todo() > 0 && beam.segments().iter().any(near), "the newest stroke is among the first");
            }
            if beam.todo() == 0 {
                break;
            }
        }
        assert!(updates > 3 && beam.done() == 1.0 && beam.version() == 1, "{updates} updates");
        assert_same(&screen(&p, decay, now), &stepped.shown(&beam), "over several updates");
        if now.is_none() {
            let whole: f64 = stepped.cells.iter().sum();
            assert!((whole - (n - 1) as f64).abs() < 1.0, "all the time of the path is on the screen: {whole} of {n}");
        }
    }
}

/// While a long path is not all lit, a playhead that goes on or back shows the picture where it is.
#[test]
fn an_unfinished_light_follows_the_playhead() {
    let p = figure(CHUNKS_20);
    let slow = Decay { ticks: Some(5000.0) };
    let mut beam = Beam::default();
    for now in [60_000, 60_400, 60_800, 70_000, 69_000, 20_000] {
        update(&mut beam, &p, (slow, Some(now)), 5000);
        assert!(beam.todo() > 0, "too long for an update");
        assert!(beam.segments().len() > 100, "{} segments at {now}", beam.segments().len());
    }
    update(&mut beam, &p, (slow, Some(-1)), 5000);
    let version = beam.version();
    update(&mut beam, &p, (slow, Some(-1)), 5000);
    assert_eq!((beam.todo(), beam.version(), beam.gain()), (0, version, 0.0), "dark before the path, and at rest");
}

/// A renderer that lost the light gets all of it again.
#[test]
fn a_light_that_was_lost_begins_again() {
    let p = figure(500);
    let mut beam = lit(&p, Decay::NEVER, None);
    let (version, segments) = (beam.version(), beam.segments().to_vec());
    let view = view();
    let input = BeamInput {
        path: &p,
        from: 0,
        to: 500,
        view: &view,
        decay: Decay::NEVER,
        now: None,
        kept: false,
        samples_max: usize::MAX,
    };
    beam.update(&input);
    assert_eq!((beam.version(), beam.segments()), (version + 1, segments.as_slice()));
}

/// A sample without a stroke is lit as long as samples are apart, once, however the path is lit.
#[test]
fn a_sample_alone_is_lit_once() {
    let mut p = XyPath::new(false);
    for k in 0..4 {
        p.cut();
        p.push(Tick(k * 10), k as f64 * 20.0, 0.0, None).expect("ascending");
    }
    assert_eq!(total(&lit(&p, Decay::NEVER, None)), 30.0, "the last one waits for what follows");
    let mut beam = lit(&p, Decay::NEVER, None);
    p.push(Tick(40), 90.0, 0.0, None).expect("ascending");
    update(&mut beam, &p, (Decay::NEVER, None), usize::MAX);
    assert_eq!(total(&beam), 10.0, "a stroke leaves it now: that alone is lit");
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
