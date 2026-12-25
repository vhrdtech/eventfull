//! The grids under an XY view's path and the tubes of its light (TL-355).

use eventfull_time::Tick;
use eventfull_view::xy::{
    GridAnchor, GridInput, GridLayout, GridWeight, PERSISTENCE_CHOICES, XyGrid, XyLook, XyModulation, XyPath, XyStyle, XyTransform, XyTube,
    YAxis,
};
use exact_units::Nanos;

const SIZE: [f64; 2] = [640.0, 420.0];

fn view(center: [f64; 2], px_per_unit: f64) -> XyTransform {
    XyTransform::new(center, px_per_unit, YAxis::Up).expect("finite")
}

fn laid_out(kind: XyGrid, t: &XyTransform, units: [&str; 2], (modulation, level): (XyModulation, f64)) -> GridLayout {
    GridLayout::new(kind, &GridInput { transform: t, size_px: SIZE, units, modulation, level })
}

fn plain(kind: XyGrid, t: &XyTransform) -> GridLayout {
    laid_out(kind, t, ["V", "V"], (XyModulation::Qpsk, 1.0))
}

fn texts(g: &GridLayout) -> Vec<&str> {
    g.labels.iter().map(|l| l.text.as_str()).collect()
}

/// The x of the grid's vertical lines, from the left.
fn verticals(g: &GridLayout) -> Vec<f32> {
    let mut xs: Vec<f32> = g.lines.iter().filter(|l| l.from[0] == l.to[0]).map(|l| l.from[0]).collect();
    xs.sort_by(f32::total_cmp);
    xs
}

#[test]
fn lines_stand_on_round_values_and_never_crowd_at_any_zoom() {
    for k in 0..200 {
        let scale = 1e-3 * 1.12_f64.powi(k);
        let t = view([0.3, -0.7], scale);
        let g = plain(XyGrid::Lines, &t);
        let xs = verticals(&g);
        assert!(xs.len() > 8, "{} lines at {scale}", xs.len());
        let least = xs.iter().zip(xs.iter().skip(1)).map(|(a, b)| b - a).fold(f32::MAX, f32::min);
        assert!(least > 12.0, "{least} points apart at {scale}");
        for l in &g.lines {
            assert!(l.from.iter().chain(&l.to).all(|v| v.abs() <= 320.5), "cut to the view: {l:?}");
        }
        let dots = plain(XyGrid::Dots, &t).dots;
        assert!((40..700).contains(&dots.len()), "{} dots at {scale}", dots.len());
    }
}

#[test]
fn a_pan_moves_labels_with_their_lines_and_leaves_their_form() {
    let here = view([0.5, 0.5], 400.0);
    let there = here.panned_px([7.0, 0.0]);
    let below = |t: &XyTransform| -> Vec<(String, f32)> {
        let g = plain(XyGrid::Lines, t);
        g.labels
            .into_iter()
            .filter(|l| l.anchor == GridAnchor::LeftBottom)
            .map(|l| (l.text, l.at[0]))
            .collect()
    };
    let (a, b) = (below(&here), below(&there));
    assert!(a.iter().any(|(t, _)| t == "0.4 V"), "{a:?}");
    let mut both = 0;
    for (text, x) in &a {
        if let Some((_, moved)) = b.iter().find(|(t, _)| t == text) {
            both += 1;
            assert!((moved - x - 7.0).abs() < 0.01, "{text} from {x} to {moved}");
        }
    }
    assert!(both >= 2, "{a:?} and {b:?}");
}

#[test]
fn a_scope_has_ten_by_eight_divisions_of_a_round_value() {
    let g = plain(XyGrid::Scope, &view([12.0, 3.0], 200.0));
    // `along` puts the axis a line stands across first
    let whole = |along: fn([f32; 2]) -> [f32; 2]| {
        let long = |l: &&eventfull_view::xy::GridLine| {
            let ([at, from], [to_at, to]) = (along(l.from), along(l.to));
            at == to_at && (to - from).abs() > 20.0
        };
        g.lines.iter().filter(long).count()
    };
    assert_eq!((whole(|p| p), whole(|[x, y]| [y, x])), (11, 9), "the lines around 10 by 8 divisions");
    let ticks = g.lines.iter().filter(|l| (l.to[0] - l.from[0]).hypot(l.to[1] - l.from[1]) < 20.0).count();
    assert_eq!(ticks, 18 * 4, "each division ticked in fifths on the middle axes");
    assert_eq!(texts(&g), ["200 mV/div"]);
    let apart = laid_out(XyGrid::Scope, &view([0.0, 0.0], 200.0), ["V", "A"], (XyModulation::Qpsk, 1.0));
    assert_eq!(texts(&apart), ["X 200 mV/div  Y 200 mA/div"]);
    let plain = laid_out(XyGrid::Scope, &view([0.0, 0.0], 200.0), ["", ""], (XyModulation::Qpsk, 1.0));
    assert_eq!(texts(&plain), ["0.2/div"], "plain numbers without a unit");
}

#[test]
fn rings_are_round_about_the_origin_wherever_it_is() {
    for center in [[0.0, 0.0], [5.0, 0.2], [300.0, -200.0]] {
        let t = view(center, 100.0);
        let g = plain(XyGrid::Polar, &t);
        let origin = t.to_screen([0.0, 0.0]);
        assert!((2..=16).contains(&g.rings.len()), "{} rings about {center:?}", g.rings.len());
        for ring in &g.rings {
            let r = |p: &[f32; 2]| (f64::from(p[0]) - origin[0]).hypot(f64::from(p[1]) - origin[1]);
            let first = r(ring.first().expect("a chord"));
            assert!(ring.iter().all(|p| (r(p) - first).abs() < 0.1), "a circle of {first} about {center:?}");
            assert!(ring.len() < 2000, "{} chords", ring.len());
        }
        for l in &g.lines {
            assert!(l.from.iter().chain(&l.to).all(|v| v.abs() <= 320.5), "spokes cut to the view: {l:?}");
        }
    }
    let g = plain(XyGrid::Polar, &view([0.0, 0.0], 100.0));
    assert_eq!(g.lines.iter().filter(|l| l.weight == GridWeight::Axis).count(), 4);
    assert!(texts(&g).contains(&"30°") && texts(&g).contains(&"1 V"), "{:?}", texts(&g));
}

/// Every symbol of a square stands in a cell of its own, in the middle of it.
#[test]
fn decision_lines_run_between_the_symbols() {
    let t = view([0.0, 0.0], 100.0);
    for (m, side) in [
        (XyModulation::Qpsk, 2),
        (XyModulation::Qam16, 4),
        (XyModulation::Qam64, 8),
        (XyModulation::Qam256, 16),
    ] {
        let g = laid_out(XyGrid::Constellation, &t, ["", ""], (m, 1.5));
        assert_eq!(g.points.len(), side * side, "{}", m.name());
        let xs = verticals(&g);
        assert_eq!(xs.len(), side + 1, "{}", m.name());
        for p in &g.points {
            let left = xs.iter().copied().rfind(|x| *x < p[0]).expect("a line to the left");
            let right = xs.iter().copied().find(|x| *x >= p[0]).expect("a line to the right");
            let middle = f32::midpoint(left, right);
            assert!((p[0] - middle).abs() < 0.01, "{} at {p:?}", m.name());
        }
        let handle = g.handle.expect("a handle");
        assert!(
            (handle[0] - 150.0).abs() < 0.01 && (handle[1] + 150.0).abs() < 0.01,
            "the outermost symbol: {handle:?}"
        );
    }
    let psk = laid_out(XyGrid::Constellation, &t, ["", ""], (XyModulation::Psk8, 1.5));
    assert_eq!((psk.points.len(), psk.lines.len(), psk.rings.len()), (8, 8, 1));
    let bpsk = laid_out(XyGrid::Constellation, &t, ["", ""], (XyModulation::Bpsk, 1.5));
    assert_eq!((bpsk.points.len(), bpsk.lines.len()), (2, 1));
    let far = laid_out(XyGrid::Constellation, &view([0.0, 0.0], 10.0), ["", ""], (XyModulation::Qam256, 1.5));
    assert!(
        far.points.is_empty() && verticals(&far).len() == 3,
        "symbols too near each other leave the frame: {far:?}"
    );
}

#[test]
fn the_level_fits_the_symbols_sent() {
    for m in XyModulation::ALL {
        let mut path = XyPath::new(false);
        for (k, [x, y]) in m.points().into_iter().cycle().take(20_480).enumerate() {
            path.push(Tick(i64::try_from(k).expect("small")), x * 0.7, y * 0.7, None).expect("ascending");
        }
        let level = m.fitted_level(&path).expect("power");
        assert!((level - 0.7).abs() < 0.07, "{}: {level}", m.name());
    }
    assert_eq!(XyModulation::Qpsk.fitted_level(&XyPath::new(false)), None, "nothing to fit");
}

#[test]
fn a_tube_brings_its_time_and_a_flash_fades_before_its_afterglow() {
    let look = XyLook::default().with_tube(XyTube::P7);
    assert_eq!(
        (look.style, look.tube, look.persistence),
        (XyStyle::Phosphor, XyTube::P7, Some(Nanos::new(3_000_000_000)))
    );
    let own = look.with_tube(XyTube::Own);
    assert_eq!(own.persistence, look.persistence, "the path's own colour leaves the time");
    for persistence in PERSISTENCE_CHOICES {
        let flash = XyTube::P7.flash_persistence(persistence).expect("a flash");
        assert!(
            persistence.or(XyTube::P7.persistence()).is_some_and(|p| flash.get() * 8 < p.get()),
            "{flash:?} of {persistence:?}"
        );
        assert_eq!(XyTube::P1.flash_persistence(persistence), None, "one layer");
    }
    for tube in XyTube::ALL {
        assert_eq!(tube.light().is_some(), tube != XyTube::Own, "{}", tube.name());
        if let Some(l) = tube.light() {
            assert!(l.hot.iter().all(|c| *c >= 0xd0), "{} towards white where it is bright", tube.name());
        }
    }
    let off = XyLook {
        grid: eventfull_view::xy::XyGridLook { strength: 0, ..XyLook::default().grid },
        ..XyLook::default()
    };
    assert!(off.with_grid(XyGrid::Scope).grid.strength > 0, "a grid chosen shows");
}

/// In a small view the angles of a polar grid that would lie on each other are left out (TL-355).
#[test]
fn angles_never_lie_on_each_other() {
    for size in [[160.0, 120.0], [300.0, 130.0], [640.0, 420.0]] {
        let t = view([0.0, 0.0], 20.0);
        let input = GridInput {
            transform: &t,
            size_px: size,
            units: ["V", "V"],
            modulation: XyModulation::Qpsk,
            level: 1.0,
        };
        let g = GridLayout::new(XyGrid::Polar, &input);
        let angles: Vec<[f32; 2]> = g.labels.iter().filter(|l| l.text.ends_with('°')).map(|l| l.at).collect();
        assert!(!angles.is_empty(), "angles at {size:?}");
        for (i, a) in angles.iter().enumerate() {
            for b in angles.iter().take(i) {
                assert!((a[0] - b[0]).abs() >= 34.0 || (a[1] - b[1]).abs() >= 14.0, "{a:?} and {b:?} at {size:?}");
            }
        }
    }
}

/// A view too small for texts beside its path keeps the grid and drops the labels (TL-355).
#[test]
fn a_small_view_has_its_grid_without_labels() {
    let t = view([0.0, 0.0], 20.0);
    for kind in [XyGrid::Lines, XyGrid::Dots, XyGrid::Scope, XyGrid::Polar, XyGrid::Constellation] {
        let laid = |size_px| {
            let (modulation, level) = (XyModulation::Qpsk, 1.0);
            GridLayout::new(kind, &GridInput { transform: &t, size_px, units: ["V", "V"], modulation, level })
        };
        let small = laid([160.0, 81.0]);
        assert!(small.labels.is_empty(), "{kind:?}");
        assert!(!small.lines.is_empty() || !small.dots.is_empty(), "{kind:?}");
        assert!(!laid(SIZE).labels.is_empty(), "{kind:?}");
    }
}
