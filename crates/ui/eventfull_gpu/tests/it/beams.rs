//! A phosphor beam's light on the GPU (TL-329): slow strokes and crossings brighter, the tail fading behind the time
//! shown, on both themes; a still view draws nothing again and a live one only its new segments. Rendered on a CPU
//! rasteriser; the pixels are read back.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use egui::{Color32, ColorImage, Rect, pos2, vec2};
use egui_kittest::{Harness, SnapshotOptions};
use eventfull_gpu::{BeamStats, GpuLanes};
use eventfull_time::Tick;
use eventfull_timeline::theme::{Mode, Theme};
use eventfull_timeline::xy::{XyLayer, XyView};
use eventfull_view::ViewContext;
use eventfull_view::xy::{XyGrid, XyGridLook, XyLook, XyPath, XyScreen, XyStyle, XyTransform, XyTube, YAxis};
use exact_units::Nanos;

use crate::gpu_harness;

const SIZE: [f32; 2] = [400.0, 300.0];

pub(crate) struct State {
    pub(crate) xy: XyView,
    theme: Theme,
    pub(crate) ctx: ViewContext,
    lanes: Rc<RefCell<Option<GpuLanes>>>,
}

impl State {
    fn stats(&self) -> BeamStats {
        self.lanes.borrow().as_ref().map(GpuLanes::beam_stats).expect("lanes")
    }
}

/// A path through (tick, x, y), y down, the ticks nanoseconds.
fn path(samples: impl IntoIterator<Item = (i64, f64, f64)>) -> XyPath {
    let mut p = XyPath::new(false);
    for (t, x, y) in samples {
        p.push(Tick(t), x, y, None).expect("ascending");
    }
    p
}

/// `path` as phosphor, a world unit a point about the middle, at `ppp` pixels a point.
fn harness(path: XyPath, on: (Mode, f32), persistence: Option<Nanos<u64>>) -> Harness<'static, State> {
    harness_of(path, on, XyLook { style: XyStyle::Phosphor, persistence, ..XyLook::default() })
}

/// `path` as `look` draws it.
pub(crate) fn harness_of(path: XyPath, (mode, ppp): (Mode, f32), look: XyLook) -> Harness<'static, State> {
    let clock = eventfull_samples::ns_clock().expect("clock");
    let ctx = ViewContext::new(clock.key());
    let mut xy = XyView::new(&ctx, &clock);
    xy.set_y_axis(YAxis::Down);
    xy.set_path(Some(XyLayer { name: "run".to_owned(), path: Arc::new(path) }));
    xy.set_transform(XyTransform::new([0.0, 0.0], 1.0, YAxis::Down).expect("finite"));
    xy.set_look(look);
    let (builder, render_state) = gpu_harness();
    let state = State { xy, theme: Theme::of(mode), ctx, lanes: Rc::default() };
    let mut h = builder.with_size(vec2(SIZE[0], SIZE[1])).with_pixels_per_point(ppp).build_ui_state(
        move |ui, s: &mut State| {
            if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
                return;
            }
            let mut lanes = s.lanes.borrow_mut();
            let lanes = lanes.get_or_insert_with(|| GpuLanes::new(ui.ctx(), Some(&render_state)).expect("a wgpu render state"));
            let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(SIZE[0], SIZE[1]));
            s.xy.show(ui, rect, (&s.theme, Some(lanes)), None);
        },
        state,
    );
    h.run_steps(3);
    h
}

pub(crate) fn image(h: &mut Harness<'_, State>) -> ColorImage {
    let img = h.render().expect("render with wgpu");
    ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw())
}

/// How far the pixel at (`x`, `y`) points from the middle is from the view's background: the light's alpha there.
pub(crate) fn light(img: &ColorImage, theme: &Theme, (x, y): (f32, f32)) -> i32 {
    let ppp = img.width() as f32 / SIZE[0];
    let at = |v: f32, size: f32| ((v + size / 2.0) * ppp) as usize;
    let far = |a: Color32, b: Color32| (0..3).map(|k| (i32::from(a[k]) - i32::from(b[k])).abs()).sum();
    far(img[(at(x, SIZE[0]), at(y, SIZE[1]))], theme.colors.bg)
}

/// Three strokes a hop apart, each 160 points long, at 1, 10 and 100 ns a point, y = -60, 0, 60.
fn strokes() -> XyPath {
    let mut p = XyPath::new(false);
    let mut t = 0;
    for (y, ns) in [(-60.0, 1), (0.0, 10), (60.0, 100)] {
        p.cut();
        for x in -80..=80 {
            p.push(Tick(t), f64::from(x), y, None).expect("ascending");
            t += ns;
        }
    }
    p
}

#[test]
fn a_slower_path_is_brighter_on_both_themes() {
    for mode in [Mode::Dark, Mode::Light] {
        for ppp in [1.0, 2.0] {
            let mut h = harness(strokes(), (mode, ppp), None);
            let img = image(&mut h);
            let theme = Theme::of(mode);
            let [fast, mid, slow] = [-60.0, 0.0, 60.0].map(|y| light(&img, &theme, (20.0, y)));
            assert!(fast > 10, "the fast one still shows: {fast} ({mode:?}, {ppp})");
            assert!(mid > fast + 60 && slow > mid + 60, "{fast} < {mid} < {slow} ({mode:?}, {ppp})");
            let halo = light(&img, &theme, (20.0, 66.0));
            assert!(halo > 5 && halo < slow / 2, "a faint halo about the core: {halo} of {slow} ({mode:?}, {ppp})");
            assert_eq!(light(&img, &theme, (20.0, 100.0)), 0, "dark beyond it ({mode:?}, {ppp})");
        }
    }
}

#[test]
fn a_crossing_is_brighter_than_its_strokes() {
    let mut p = path((-80..=80).map(|k| (i64::from(k) + 80, f64::from(k), 0.0)));
    p.cut();
    for k in -80..=80 {
        p.push(Tick(i64::from(k) + 300), 0.0, f64::from(k), None).expect("ascending");
    }
    let mut h = harness(p, (Mode::Dark, 1.0), None);
    let img = image(&mut h);
    let theme = Theme::of(Mode::Dark);
    let [cross, across, down] = [(0.0, 0.0), (40.0, 0.0), (0.0, 40.0)].map(|at| light(&img, &theme, at));
    assert!((across - down).abs() < 12, "even strokes: {across}, {down}");
    assert!(cross > across + 30, "{cross} over {across}");
}

/// A stroke cut into many segments has no beads where they meet.
#[test]
fn a_stroke_of_many_segments_is_even() {
    let mut h = harness(path((-300..=300).map(|k| (i64::from(k) + 300, f64::from(k) * 0.3, 0.0))), (Mode::Dark, 1.0), None);
    let img = image(&mut h);
    let theme = Theme::of(Mode::Dark);
    let along: Vec<i32> = (-60..=60).map(|x| light(&img, &theme, (x as f32, 0.0))).collect();
    let (min, max) = (along.iter().min().expect("some"), along.iter().max().expect("some"));
    assert!(max - min <= 6, "{min} to {max}");
}

/// Light falls behind the time shown, and the path after it is dark.
#[test]
fn the_tail_fades_behind_the_time_shown() {
    let p = path((-150..=150).map(|k| ((i64::from(k) + 150) * 1000, f64::from(k), 40.0)));
    let mut h = harness(p, (Mode::Dark, 1.0), Some(Nanos::new(100_000)));
    let theme = Theme::of(Mode::Dark);
    let img = image(&mut h);
    let [old, mid, new] = [-145.0, 0.0, 140.0].map(|x| light(&img, &theme, (x, 40.0)));
    assert!(old < mid && mid < new, "{old} < {mid} < {new} at the path's end");
    h.state().ctx.update(|s| s.cursor = Some(Tick(150_000))).expect("updates");
    h.run_steps(2);
    let img = image(&mut h);
    let [old, new, after] = [-100.0, -10.0, 60.0].map(|x| light(&img, &theme, (x, 40.0)));
    assert!(old < new, "{old} < {new} behind the cursor");
    assert_eq!(after, 0, "dark after it");
}

#[test]
fn a_still_view_draws_nothing_and_a_live_one_only_its_new_segments() {
    let sample = |k: i64| (k * 1000, (k as f64 * 0.01).sin() * 150.0, (k as f64 * 0.013).cos() * 100.0);
    let mut h = harness(path((0..2000).map(sample)), (Mode::Dark, 1.0), None);
    image(&mut h);
    let first = h.state().stats();
    assert!(first.segments_drawn > 100 && first.redrawn == 1, "{first:?}");
    for _ in 0..3 {
        h.step();
        image(&mut h);
    }
    assert_eq!(h.state().stats(), first, "still");
    let p = h.state_mut().xy.path_mut().expect("a path");
    for (t, x, y) in (2000..2040).map(sample) {
        p.push(Tick(t), x, y, None).expect("ascending");
    }
    h.step();
    let grown = image(&mut h);
    let live = h.state().stats();
    assert_eq!(live.redrawn, 1, "the light before stays");
    assert!((1..=80).contains(&(live.segments_drawn - first.segments_drawn)), "{live:?}");

    let mut whole = harness(path((0..2040).map(sample)), (Mode::Dark, 1.0), None);
    let whole = image(&mut whole);
    let off = grown
        .pixels()
        .iter()
        .zip(whole.pixels())
        .filter(|(a, b)| (0..3).any(|k| a[k].abs_diff(b[k]) > 8))
        .count();
    assert!(off < 60, "grown frame by frame as drawn at once: {off} pixels differ");
}

/// The light of a beam no longer shown leaves the GPU.
#[test]
fn the_light_goes_with_the_phosphor_look() {
    let mut h = harness(strokes(), (Mode::Dark, 1.0), None);
    image(&mut h);
    let kept = |h: &Harness<'_, State>| h.state().lanes.borrow().as_ref().map_or(0, GpuLanes::beams_kept);
    assert_eq!(kept(&h), 1);
    h.state_mut().xy.set_look(XyLook::default());
    h.run_steps(3);
    // lanes learn of a pass when they draw: the next beam shown is the only one left
    h.state_mut()
        .xy
        .set_look(XyLook { style: XyStyle::Phosphor, persistence: None, ..XyLook::default() });
    h.run_steps(3);
    assert_eq!(kept(&h), 1);
}

/// A slow outline with a small fast ripple, zoomed in on a turn: what the phosphor is for.
fn ripple() -> XyPath {
    path((0..40_000).map(|k| {
        let a = f64::from(k) / 40_000.0 * core::f64::consts::TAU;
        let r = 1.0 + 0.012 * (a * 190.0).sin() + 0.004 * (a * 1733.0).sin();
        let (x, y) = (a.cos() * r, (a.sin() * 2.0).tanh() * r);
        (i64::from(k) * 1000, x * 1500.0 - 1420.0, y * 1500.0 - 700.0)
    }))
}

fn ripple_picture(mode: Mode, name: &str) {
    let mut h = harness(ripple(), (mode, 2.0), None);
    h.snapshot_options(name, &SnapshotOptions::new().threshold(1.0));
}

#[test]
fn the_ripple_glows_where_the_beam_turns_on_dark() {
    ripple_picture(Mode::Dark, "xy_phosphor_ripple_dark");
}

#[test]
fn the_ripple_glows_where_the_beam_turns_on_light() {
    ripple_picture(Mode::Light, "xy_phosphor_ripple_light");
}

/// Glass rounds the screen's corners, darkens it towards them, leaves its middle, and spreads the beam's light where the
/// flat screen is dark; the same state draws the same pixels, and a still view draws no light again (TL-361).
#[test]
fn glass_rounds_shades_and_spreads_and_costs_nothing_while_still() {
    let look = |glass| XyLook {
        screen: XyScreen::Clear,
        glass,
        ..XyLook::default().with_tube(XyTube::P31)
    };
    let look = |glass| XyLook { persistence: None, ..look(glass) };
    for ppp in [1.0, 2.0] {
        let mut h = harness_of(strokes(), (Mode::Dark, ppp), look(0));
        let flat = image(&mut h);
        let before = h.state().stats();
        h.state_mut().xy.set_look(look(100));
        h.run_steps(3);
        let glass = image(&mut h);
        assert_eq!(h.state().stats(), before, "the light is kept, only its spread is new");
        h.run_steps(5);
        assert_eq!(image(&mut h).pixels(), glass.pixels(), "no flicker");
        assert_eq!(h.state().stats(), before, "a still view");
        let screen = h.state().xy.screen_theme(&Theme::of(Mode::Dark), true);
        let at = |img: &ColorImage, x: f32, y: f32| img[((x * ppp) as usize, (y * ppp) as usize)];
        let bottom = SIZE[1] - 1.0;
        assert_eq!(at(&flat, 0.5, bottom), screen.colors.bg, "square and flat");
        assert_eq!(at(&glass, 0.5, bottom), Theme::of(Mode::Dark).colors.surface, "round");
        let ground = |x, y| at(&glass, x, y).g();
        assert!(ground(20.0, 280.0) + 8 < screen.colors.bg.g(), "darker by the corner: {}", ground(20.0, 280.0));
        let [near, far] = [(20.0, 80.0), (-150.0, 100.0)].map(|p| (light(&flat, &screen, p), light(&glass, &screen, p)));
        assert_eq!((near.0, far.0), (0, 0), "dark on a flat screen");
        assert!(near.1 > 8, "light spreads around the stroke: {near:?}");
        assert!(at(&glass, 220.0, 230.0).g() > screen.colors.bg.g(), "and is light, not shade");
    }
}

/// A scope's picture: P31 behind clear glass, the graticule at a low strength.
#[test]
fn a_ripple_on_a_real_screen() {
    let look = XyLook {
        screen: XyScreen::Clear,
        glass: 50,
        persistence: None,
        grid: XyGridLook { kind: XyGrid::Scope, strength: 25, ..XyGridLook::default() },
        ..XyLook::default().with_tube(XyTube::P31)
    };
    let mut h = harness_of(ripple(), (Mode::Dark, 2.0), look);
    h.snapshot_options("xy_screen_glass", &SnapshotOptions::new().threshold(1.0));
}

/// P7's light is blue where the beam has just been and yellow-green behind it, the same on both themes (TL-355).
#[test]
fn a_p7_trace_turns_from_blue_to_yellow_green_as_it_ages() {
    let p = || path((-150..=150).map(|k| ((i64::from(k) + 150) * 1000, f64::from(k), 40.0)));
    let look = XyLook {
        persistence: Some(Nanos::new(200_000)),
        ..XyLook::default().with_tube(XyTube::P7)
    };
    let mut pixels = Vec::new();
    for mode in [Mode::Dark, Mode::Light] {
        let mut h = harness_of(p(), (mode, 1.0), look);
        let img = image(&mut h);
        let screen = Theme::of(Mode::Dark);
        // how much more blue than green the light is, just behind the beam and half way back
        let blue = |x: f32| {
            let c = img[((x + SIZE[0] / 2.0) as usize, (40.0 + SIZE[1] / 2.0) as usize)];
            assert!(light(&img, &screen, (x, 40.0)) > 30, "{c:?} still shows at {x} ({mode:?})");
            i32::from(c.b()) - i32::from(c.g())
        };
        let (new, old) = (blue(146.0), blue(20.0));
        assert!(old < -20, "yellow-green: {old} ({mode:?})");
        assert!(new > old + 40, "bluer by the beam: {new} over {old} ({mode:?})");
        assert_eq!(light(&img, &screen, (0.0, -60.0)), 0, "a dark screen ({mode:?})");
        pixels.push(img);
    }
    let differ = pixels[0].pixels().iter().zip(pixels[1].pixels()).filter(|(a, b)| a != b).count();
    // the buttons and menus follow the theme, along the top
    assert!(differ < 40 * SIZE[0] as usize, "{differ} pixels differ between the themes");
}
