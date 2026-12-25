//! The XY view's model (TL-150): world to screen, a path's samples by time and by place, its trace at any zoom, and a
//! run's path read from the store.

use eventfull_datagen::pose::figure_eight;
use eventfull_samples::xy::{PoseRun, PoseSeries, PoseStore};
use eventfull_store::{Store, StoreOptions};
use eventfull_time::{ClockKey, Tick, TickSpan};
use eventfull_view::xy::{
    Bounds, FIT_MARGIN, Trace, TraceView, XyChannel, XyError, XyPath, XyPathError, XyRead, XyReadOn, XyRuns, XyTracks, XyTransform, YAxis,
    read_path, runs_with,
};

const MS: i64 = 1_000_000;

/// The tick of sample `k`, a millisecond apart.
fn ms(k: usize) -> Tick {
    Tick(i64::try_from(k).expect("a small index") * MS)
}

/// `n` poses of figure-eight `variant`, a millisecond apart.
fn eight(variant: u32, n: usize) -> XyPath {
    let mut b = XyPath::new(true);
    for k in 0..n {
        let p = figure_eight(variant, k as u64);
        b.push(ms(k), p.x_m, p.y_m, Some(p.heading_rad)).expect("ascending");
    }
    b
}

fn close(a: [f64; 2], b: [f64; 2], eps: f64) -> bool {
    (a[0] - b[0]).abs() <= eps && (a[1] - b[1]).abs() <= eps
}

#[test]
fn a_transform_maps_both_ways_pans_and_zooms_about_a_point() {
    let t = XyTransform::new([1.0, 2.0], 100.0, YAxis::Up).expect("finite");
    assert_eq!(t.to_screen([1.0, 2.0]), [0.0, 0.0], "the centre at the view's centre");
    assert_eq!(t.to_screen([2.0, 3.0]), [100.0, -100.0], "y up runs up the screen");
    let down = XyTransform::new([1.0, 2.0], 100.0, YAxis::Down).expect("finite");
    assert_eq!(down.to_screen([2.0, 3.0]), [100.0, 100.0], "y down runs down");
    for p in [[0.3, -4.0], [7.5, 2.25]] {
        assert!(close(t.to_world(t.to_screen(p)), p, 1e-12));
        assert!(close(down.to_world(down.to_screen(p)), p, 1e-12));
    }
    let up = t.direction(core::f64::consts::FRAC_PI_2);
    assert!(close(up, [0.0, -1.0], 1e-12), "a heading of +y points up the screen: {up:?}");

    let under = [37.0, -12.0];
    let w = t.to_world(under);
    let z = t.zoomed_about(under, 3.0);
    assert!(close(z.to_world(under), w, 1e-12), "the point under the pointer stays");
    assert_eq!(z.px_per_unit(), 300.0);
    let p = t.panned_px([10.0, 5.0]);
    assert!(close(p.to_screen(w), [under[0] + 10.0, under[1] + 5.0], 1e-9), "the world moves with a drag");
    assert_eq!(t.zoomed_about(under, f64::NAN), t, "a factor that is no number changes nothing");
    assert!(XyTransform::new([f64::NAN, 0.0], 1.0, YAxis::Up).is_none());
}

#[test]
fn a_fit_shows_the_bounds_with_a_margin() {
    let b = Bounds::new([-2.0, -1.0], [2.0, 1.0]);
    let t = XyTransform::fit(b, [800.0, 600.0], YAxis::Up).expect("room");
    assert_eq!(t.center(), [0.0, 0.0]);
    let room = 800.0 * (1.0 - 2.0 * FIT_MARGIN);
    assert!((t.px_per_unit() - room / 4.0).abs() < 1e-9, "the wider side fills the view: {}", t.px_per_unit());
    let v = t.visible([800.0, 600.0]);
    assert!(v.min[0] < -2.0 && v.max[0] > 2.0 && v.min[1] < -1.0 && v.max[1] > 1.0, "{v:?}");
    let point = XyTransform::fit(Bounds::new([3.0, 4.0], [3.0, 4.0]), [800.0, 600.0], YAxis::Up).expect("room");
    assert_eq!((point.center(), point.px_per_unit()), ([3.0, 4.0], 1.0), "a point keeps a unit scale");
    assert!(XyTransform::fit(b, [0.0, 600.0], YAxis::Up).is_none(), "no room");
}

#[test]
fn a_path_refuses_ticks_out_of_order_and_cuts_at_points_that_are_no_numbers() {
    let mut b = XyPath::new(false);
    b.push(Tick(10), 0.0, 0.0, None).expect("first");
    assert_eq!(b.push(Tick(10), 1.0, 1.0, None), Err(XyPathError::Order { last: Tick(10), tick: Tick(10) }));
    b.push(Tick(20), 1.0, 0.0, None).expect("ascending");
    b.push(Tick(30), f64::NAN, 0.0, None).expect("a cut");
    b.push(Tick(40), 2.0, 0.0, None).expect("ascending");
    b.cut();
    b.push(Tick(50), 3.0, 0.0, None).expect("ascending");
    let p = b;
    assert_eq!(p.len(), 4, "the point that is no number is left out");
    assert_eq!(p.pieces(), &[0, 2, 3]);
    assert!(!p.has_heading());
    assert_eq!(p.heading(0), None);
    assert_eq!(p.bounds(), Some(Bounds::new([0.0, 0.0], [3.0, 0.0])));
    assert_eq!(p.extent(), TickSpan::new(Tick(10), Tick(51)));
}

#[test]
fn samples_by_time_hold_the_last_at_or_before_a_tick() {
    let p = eight(0, 1000);
    assert_eq!(p.sample_at(Tick(-1)), None, "before the first");
    assert_eq!(p.sample_at(Tick(0)), Some(0));
    assert_eq!(p.sample_at(Tick(5 * MS + 3)), Some(5));
    assert_eq!(p.sample_at(Tick(999 * MS)), Some(999));
    assert_eq!(p.sample_at(Tick(999 * MS + 1)), None, "after the last");
    let span = TickSpan::new(Tick(10 * MS), Tick(20 * MS)).expect("ordered");
    assert_eq!(p.samples_in(span), 10..20);
    let after = TickSpan::new(Tick(5000 * MS), Tick(6000 * MS)).expect("ordered");
    assert!(p.samples_in(after).is_empty());
}

/// The nearest sample from the boxes is the nearest by a scan of every sample, or none past the reach.
#[test]
fn the_nearest_sample_is_the_one_a_scan_finds() {
    let p = eight(1, 20_000);
    let mut rng = eventfull_datagen::Rng::new(5);
    for _ in 0..500 {
        let q = [rng.unit() * 3.0 - 1.5, rng.unit() * 1.0 - 0.5];
        let reach = rng.unit() * 0.2;
        let scan = (0..p.len())
            .map(|i| {
                let a = p.point(i).expect("a sample");
                (i, (a[0] - q[0]).hypot(a[1] - q[1]))
            })
            .filter(|(_, d)| *d <= reach)
            .min_by(|a, b| a.1.total_cmp(&b.1));
        let got = p.nearest(q, reach);
        match (got, scan) {
            (None, None) => {}
            (Some(g), Some((_, d))) => {
                let a = p.point(g).expect("a sample");
                assert!(((a[0] - q[0]).hypot(a[1] - q[1]) - d).abs() < 1e-12, "{q:?}: {g} at {d}");
            }
            other => panic!("{q:?} within {reach}: {other:?}"),
        }
    }
}

/// Where the figure crosses itself, a drag along the path keeps to the branch it came along.
#[test]
fn a_drag_through_the_crossing_keeps_its_branch() {
    let p = eight(0, 8000);
    // the figure crosses at the origin, at a quarter and three quarters of the lap's samples apart (0 and 4000)
    let at = [0.0, 0.0];
    let first = p.nearest_along(at, 0.05, 50).expect("the first branch");
    let second = p.nearest_along(at, 0.05, 3950).expect("the second branch");
    assert!(first < 200, "from sample 50: {first}");
    assert!((3800..4200).contains(&second), "from sample 3950: {second}");
    assert_eq!(p.nearest_along([5.0, 5.0], 0.05, 10), None, "nothing within reach");
    let ahead = p.point(1500).expect("a sample");
    assert_eq!(
        p.nearest_along(ahead, 0.05, 1450),
        Some(1500),
        "the nearest sample on the branch, not the first in reach"
    );
}

/// Every sample on screen lies within the tolerance of the polyline drawn between the samples drawn either side of it.
fn assert_faithful(p: &XyPath, view: &TraceView, trace: &Trace, step: f64) {
    let drawn = trace.samples();
    assert!(drawn.is_sorted(), "samples in order");
    let half = view.size_px.map(|s| s / 2.0);
    let on_screen = |s: [f64; 2]| s[0].abs() <= half[0] && s[1].abs() <= half[1];
    let screen = |i: usize| view.transform.to_screen(p.point(i).expect("a sample"));
    let tol = step * 2f64.sqrt() + 1e-3;
    for w in drawn.windows(2) {
        let &[from, to] = w else { continue };
        let (a, b) = (screen(from), screen(to));
        for i in from..to {
            let s = screen(i);
            if !on_screen(s) {
                continue;
            }
            let ab = [b[0] - a[0], b[1] - a[1]];
            let len_sq = ab[0] * ab[0] + ab[1] * ab[1];
            let t = if len_sq > 0.0 {
                (((s[0] - a[0]) * ab[0] + (s[1] - a[1]) * ab[1]) / len_sq).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let d = (s[0] - a[0] - t * ab[0]).hypot(s[1] - a[1] - t * ab[1]);
            assert!(d <= tol, "sample {i} strays {d} points from the line {from}..{to}");
        }
    }
}

/// A lap draws at the step asked in points that grow with its length on screen; ten minutes at 1 kHz, 75 laps over each
/// other, keep to the budget at a coarser step; zoomed in, the parts off screen cost next to nothing.
#[test]
fn a_long_path_traces_within_its_budget() {
    let size_px = [800.0, 600.0];
    let lap = eight(0, 8000);
    let fit = XyTransform::fit(lap.bounds().expect("bounds"), size_px, YAxis::Up).expect("room");
    let view = TraceView { transform: fit, size_px, step_px: 1.0, points_max: 20_000 };
    let mut trace = Trace::default();
    let step = lap.trace(&view, 0..lap.len(), &mut trace);
    assert_eq!(step, 1.0, "one lap fits at the step asked");
    // the lap is about 6 m long, 293 points a metre
    assert!((1000..2000).contains(&trace.len()), "{} points for a lap", trace.len());
    assert_faithful(&lap, &view, &trace, step);

    let p = eight(0, 600_000);
    let step = p.trace(&view, 0..p.len(), &mut trace);
    assert!(trace.len() <= 20_000 && step > 1.0, "{} points at {step} for 600 000 samples", trace.len());
    assert_eq!(trace.samples().first(), Some(&0));
    assert_eq!(trace.samples().last(), Some(&(p.len() - 1)), "the path's end is drawn");
    assert_eq!(trace.polylines().count(), 1, "one piece");
    assert_faithful(&p, &view, &trace, step);

    let close_up = TraceView { transform: fit.zoomed_about([200.0, 0.0], 20.0), ..view };
    let step = lap.trace(&close_up, 0..lap.len(), &mut trace);
    assert!(trace.len() < 2000, "zoomed in: {} points", trace.len());
    assert_faithful(&lap, &close_up, &trace, step);

    let lap = 8000;
    p.trace(&view, lap..2 * lap, &mut trace);
    assert!(trace.samples().iter().all(|i| (lap..2 * lap).contains(i)), "a stretch draws only its samples");
    assert_eq!((trace.samples().first(), trace.samples().last()), (Some(&lap), Some(&(2 * lap - 1))));
}

#[test]
fn pieces_draw_as_polylines_of_their_own() {
    let mut b = XyPath::new(false);
    for k in 0..1000 {
        if k == 600 {
            b.cut();
        }
        b.push(Tick(k), f64::from(k as u16) * 0.01, 0.0, None).expect("ascending");
    }
    let p = b;
    let size_px = [400.0, 300.0];
    let view = TraceView {
        transform: XyTransform::fit(p.bounds().expect("bounds"), size_px, YAxis::Up).expect("room"),
        size_px,
        step_px: 1.0,
        points_max: 10_000,
    };
    let mut trace = Trace::default();
    p.trace(&view, 0..p.len(), &mut trace);
    let lines: Vec<usize> = trace.polylines().map(<[[f32; 2]]>::len).collect();
    assert_eq!(lines.len(), 2, "{lines:?}");
    let first_of_second = lines.first().and_then(|n| trace.samples().get(*n)).copied();
    assert_eq!(first_of_second, Some(600), "the second starts at the cut");
}

#[test]
fn a_run_path_reads_from_the_store_and_its_siblings_are_found() {
    let s = PoseStore::new(3, 20_000).expect("pose store");
    let [x, y, heading] = s.tracks.map(XyChannel::of);
    let tracks = XyTracks { x, y, heading: Some(heading) };
    let clock = eventfull_samples::ns_clock().expect("clock").key();
    assert_eq!(runs_with(&s.store, &tracks).expect("runs"), {
        let mut r = s.runs.clone();
        r.sort_unstable();
        r
    });
    for (variant, run) in s.runs.iter().enumerate() {
        let p = read_path(&s.store, *run, &tracks, clock).expect("a path");
        assert_eq!(p.len(), 20_000);
        assert_eq!(p.pieces(), &[0]);
        for k in [0usize, 1, 7777, 19_999] {
            let want = figure_eight(variant as u32, k as u64);
            assert_eq!(p.tick(k), Some(ms(k)));
            assert!(close(p.point(k).expect("sample"), [want.x_m, want.y_m], 1e-6), "run {variant} sample {k}");
            assert!((p.heading(k).expect("heading") - want.heading_rad).abs() < 1e-6);
        }
    }
    let run = s.current();
    let other = read_path(&s.store, run, &tracks, ClockKey(9));
    assert!(matches!(other, Err(XyError::OtherClock { clock: Some(c), .. }) if c == clock), "{other:?}");
    let wide = XyTracks { x: XyChannel { track: s.tracks[0], channel: 1 }, ..tracks };
    assert!(matches!(read_path(&s.store, run, &wide, clock), Err(XyError::NoChannel(_))));
    let flat = read_path(&s.store, run, &XyTracks { heading: None, ..tracks }, clock).expect("no heading");
    assert!(!flat.has_heading());
}

/// The samples, points and boxes of two paths are the same.
fn assert_same_path(a: &XyPath, b: &XyPath) {
    assert_eq!(a.ticks(), b.ticks());
    assert_eq!(a.pieces(), b.pieces());
    assert_eq!(a.bounds(), b.bounds());
    for i in 0..a.len() {
        assert_eq!(a.point(i), b.point(i), "sample {i}");
        assert_eq!(a.heading(i), b.heading(i), "sample {i}");
    }
}

#[test]
fn a_path_grown_sample_by_sample_answers_as_one_pushed_at_once() {
    let whole = eight(1, 5000);
    let mut grown = XyPath::new(true);
    let mut trace = Trace::default();
    for k in 0..5000 {
        let p = figure_eight(1, k as u64);
        grown.push(ms(k), p.x_m, p.y_m, Some(p.heading_rad)).expect("ascending");
        if k % 777 == 0 {
            let near = grown.nearest(grown.point(k).expect("pushed"), 0.0);
            assert_eq!(near.and_then(|i| grown.tick(i)), Some(ms(k)), "the newest sample is found by place at {k}");
        }
    }
    assert_same_path(&grown, &whole);
    let size_px = [800.0, 600.0];
    let view = TraceView {
        transform: XyTransform::fit(whole.bounds().expect("bounds"), size_px, YAxis::Up).expect("room"),
        size_px,
        step_px: 1.0,
        points_max: 100_000,
    };
    let mut again = Trace::default();
    whole.trace(&view, 0..whole.len(), &mut trace);
    grown.trace(&view, 0..grown.len(), &mut again);
    assert_eq!(trace, again, "the same boxes draw the same trace");
}

#[test]
fn a_trace_goes_on_over_the_samples_a_path_grew_by() {
    let whole = eight(0, 8000);
    let size_px = [800.0, 600.0];
    let view = TraceView {
        transform: XyTransform::fit(whole.bounds().expect("bounds"), size_px, YAxis::Up).expect("room"),
        size_px,
        step_px: 1.0,
        points_max: 100_000,
    };
    let mut grown = eight(0, 3000);
    let mut on = Trace::default();
    grown.trace(&view, 0..grown.len(), &mut on);
    for k in 3000..8000 {
        let p = figure_eight(0, k as u64);
        grown.push(ms(k), p.x_m, p.y_m, Some(p.heading_rad)).expect("ascending");
    }
    assert!(grown.trace_on(&view, 3000, 0..8000, &mut on), "within the points allowed");
    let mut full = Trace::default();
    whole.trace(&view, 0..8000, &mut full);
    assert_eq!(on.samples().last(), Some(&7999), "drawn to the newest sample");
    assert!(on.samples().is_sorted_by(|a, b| a < b), "samples in order");
    assert!(
        on.len() <= full.len() + 1,
        "one point more than a whole trace at most: {} vs {}",
        on.len(),
        full.len()
    );
    assert_eq!(on.polylines().count(), 1, "one piece");

    let tight = TraceView { points_max: on.len() + 2, ..view };
    for k in 8000..12_000 {
        let p = figure_eight(0, k as u64);
        grown.push(ms(k), p.x_m, p.y_m, Some(p.heading_rad)).expect("ascending");
    }
    assert!(!grown.trace_on(&tight, 8000, 0..12_000, &mut on), "past the points allowed: trace it whole");
    assert!(
        !grown.trace_on(&view, 5000, 0..12_000, &mut Trace::default()),
        "a trace that does not end before `from`"
    );
}

/// The series of a pose run: x, y and heading.
fn pose_tracks(run: &PoseRun) -> XyTracks {
    let [x, y, heading] = run.tracks.map(XyChannel::of);
    XyTracks { x, y, heading: Some(heading) }
}

#[test]
fn a_live_path_reads_on_past_its_items_across_a_seal() {
    let dir = tempfile::tempdir().expect("scratch");
    let store = Store::open(&dir.path().join("run.wwt"), StoreOptions::deterministic()).expect("store");
    let clock = eventfull_samples::ns_clock().expect("clock").key();
    let mut run = PoseRun::begin(&store, 2).expect("run");
    let tracks = pose_tracks(&run);
    let mut held = store.read_run(run.id()).expect("held");
    let mut read = XyRead::new(tracks, clock);
    let mut path = XyPath::new(true);
    let mut step = |store: &Store, held: &mut eventfull_store::HeldRun, path: &mut XyPath| {
        let r = store.refresh_held(held);
        assert!(r.failed.is_none(), "{:?}", r.failed);
        read.read_on(XyRuns::of(held), path).expect("read on")
    };

    run.push(1000).expect("push");
    assert_eq!(
        step(&store, &mut held, &mut path),
        XyReadOn { samples: 3000, points: 1000, waiting: 0, left: 0 },
        "open frames read"
    );
    assert_eq!(step(&store, &mut held, &mut path), XyReadOn::default(), "nothing new, nothing read");
    run.seal().expect("seal");
    run.push(2500).expect("push");
    assert_eq!(
        step(&store, &mut held, &mut path),
        XyReadOn { samples: 4500, points: 1500, waiting: 0, left: 0 },
        "past the seal, only the new samples"
    );
    run.seal().expect("seal");
    assert_eq!(step(&store, &mut held, &mut path), XyReadOn::default(), "sealed samples are not read again");

    run.push_one(PoseSeries::X, 3000).expect("x ahead");
    assert_eq!(
        step(&store, &mut held, &mut path),
        XyReadOn { samples: 500, points: 0, waiting: 500, left: 0 },
        "x waits for y and the heading"
    );
    run.push_one(PoseSeries::Y, 3000).expect("y");
    run.push_one(PoseSeries::Heading, 2800).expect("heading behind");
    assert_eq!(step(&store, &mut held, &mut path), XyReadOn { samples: 800, points: 300, waiting: 200, left: 0 });
    run.push(3000).expect("heading");
    assert_eq!(step(&store, &mut held, &mut path), XyReadOn { samples: 200, points: 200, waiting: 0, left: 0 });
    assert_eq!(read.next_item(), 3000);
    assert_eq!(read.settle(&mut path).expect("settle"), 0, "nothing left to join");

    let id = run.close().expect("close");
    let whole = read_path(&store, id, &tracks, clock).expect("a path");
    assert_eq!(whole.len(), 3000);
    assert_same_path(&path, &whole);
}

#[test]
fn a_path_read_on_settles_the_x_samples_left_waiting() {
    let dir = tempfile::tempdir().expect("scratch");
    let store = Store::open(&dir.path().join("run.wwt"), StoreOptions::deterministic()).expect("store");
    let clock = eventfull_samples::ns_clock().expect("clock").key();
    let mut run = PoseRun::begin(&store, 0).expect("run");
    let tracks = pose_tracks(&run);
    run.push(500).expect("push");
    run.push_one(PoseSeries::X, 800).expect("x ahead");
    let held = store.read_run(run.id()).expect("held");
    let mut read = XyRead::new(tracks, clock);
    let mut path = XyPath::new(true);
    assert_eq!(
        read.read_on(XyRuns::of(&held), &mut path).expect("read"),
        XyReadOn { samples: 1800, points: 500, waiting: 300, left: 0 }
    );
    assert_eq!(read.settle(&mut path).expect("settle"), 300, "y and the heading held from their last samples");
    assert_eq!(path.len(), 800);
    assert_eq!(path.point(799).map(|p| p[1]), path.point(499).map(|p| p[1]), "y held");
    drop(held);
    let id = run.close().expect("close");
    assert_same_path(&path, &read_path(&store, id, &tracks, clock).expect("a path"));
}

/// A path read a step a time takes no more than the step from each series, and ends as one read at once, also where x
/// runs on past the others (TL-374).
#[test]
fn a_path_read_in_steps_is_the_path_read_at_once() {
    let dir = tempfile::tempdir().expect("scratch");
    let store = Store::open(&dir.path().join("run.wwt"), StoreOptions::deterministic()).expect("store");
    let clock = eventfull_samples::ns_clock().expect("clock").key();
    let mut run = PoseRun::begin(&store, 0).expect("run");
    let tracks = pose_tracks(&run);
    run.push(5000).expect("push");
    run.push_one(PoseSeries::X, 8000).expect("x ahead");
    let id = run.close().expect("close");
    let held = store.read_run(id).expect("held");
    let mut read = XyRead::new(tracks, clock);
    let mut path = XyPath::new(true);
    let mut steps = 0;
    loop {
        let step = read.read_step(XyRuns::of(&held), &mut path, 300).expect("a step");
        assert!((1..=900).contains(&step.samples), "{step:?}");
        steps += 1;
        if step.left == 0 {
            break;
        }
    }
    read.settle(&mut path).expect("settle");
    assert_eq!((steps, path.len()), (27, 8000), "300 of 8000 a step");
    assert_same_path(&path, &read_path(&store, id, &tracks, clock).expect("a path"));
}
