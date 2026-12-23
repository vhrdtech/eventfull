//! The XY view (TL-150): a path in the plane linked to the timeline's view through a context, both ways.

use std::sync::Arc;

use egui::{Event, Modifiers, MouseWheelUnit, PointerButton, Pos2, Rect, TouchPhase, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use eventfull_datagen::pose::figure_eight;
use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan};
use eventfull_timeline::phosphor::{BeamFrame, BeamProvider};
use eventfull_timeline::theme::{Mode, Theme};
use eventfull_timeline::xy::{POINTS_MAX, XyFrame, XyLayer, XyView};
use eventfull_view::xy::{XyLook, XyPath, XyStyle};
use eventfull_view::{Selection, Skim, ViewContext, ViewState, Window};

use exact_units::Nanos;

use crate::cpu_harness;

const MS: i64 = 1_000_000;
const SIZE: [f32; 2] = [640.0, 420.0];
/// Samples of the path: three quarters of a lap, so no part of it crosses another lap.
const SAMPLES: usize = 6000;

struct State {
    ctx: ViewContext,
    xy: XyView,
    /// The timeline's view, linked to the same context.
    view: ViewState,
    /// The frame the view last drew.
    frame: Option<XyFrame>,
    /// What draws the phosphor; none as on a host without a GPU.
    beams: Option<Beams>,
    /// The looks a person chose.
    looks: Vec<XyLook>,
}

/// A provider that notes the beam of each frame it is given: its version and its segments.
#[derive(Default)]
struct Beams(Vec<(u64, usize)>);

impl BeamProvider for Beams {
    fn beam(&mut self, frame: &BeamFrame<'_>) -> Option<egui::Shape> {
        self.0.push((frame.beam.version(), frame.beam.segments().len()));
        None
    }
}

/// `n` poses of figure-eight `variant`, a millisecond apart.
fn eight(variant: u32, n: usize) -> Arc<XyPath> {
    let mut b = XyPath::new(true);
    for k in 0..n {
        let p = figure_eight(variant, k as u64);
        b.push(tick(k), p.x_m, p.y_m, Some(p.heading_rad)).expect("ascending");
    }
    Arc::new(b)
}

fn tick(k: usize) -> Tick {
    Tick(i64::try_from(k).expect("a small index") * MS)
}

fn harness(path: Option<Arc<XyPath>>) -> Harness<'static, State> {
    harness_with(path, None)
}

fn harness_with(path: Option<Arc<XyPath>>, beams: Option<Beams>) -> Harness<'static, State> {
    let clock = eventfull_samples::ns_clock().expect("clock");
    let ctx = ViewContext::new(clock.key());
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(6.0)).expect("window");
    let mut xy = XyView::new(&ctx, &clock);
    let mut view = ViewState::new(clock, window).expect("view");
    view.link(&ctx).expect("same clock");
    xy.set_path(path.map(|path| XyLayer { name: "run".to_owned(), path }));
    let theme = Theme::of(Mode::Light);
    let state = State { ctx, xy, view, frame: None, beams, looks: Vec::new() };
    let mut h = cpu_harness().with_size(vec2(SIZE[0], SIZE[1])).with_step_dt(1.0 / 60.0).build_ui_state(
        move |ui, s: &mut State| {
            if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
                return;
            }
            let rect = Rect::from_min_size(ui.min_rect().min, vec2(SIZE[0], SIZE[1]));
            let mut seen = None;
            let mut grid = |_: &egui::Painter, f: &XyFrame| seen = Some(*f);
            let beams = s.beams.as_mut().map(|b| b as &mut dyn BeamProvider);
            let shown = s.xy.show(ui, rect, (&theme, beams), Some(&mut grid));
            s.looks.extend(shown.look_changed);
            s.frame = seen;
            s.view.sync();
        },
        state,
    );
    h.run_steps(3);
    h
}

/// Where sample `i` of the view's path was drawn.
fn at(h: &Harness<'_, State>, i: usize) -> Pos2 {
    let s = h.state();
    let p = s.xy.path().and_then(|l| l.path.point(i)).expect("a sample");
    s.frame.expect("drawn").to_screen(p)
}

fn click(h: &mut Harness<'_, State>, p: Pos2) {
    let press = |pressed| Event::PointerButton {
        pos: p,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    h.event(Event::PointerMoved(p));
    h.event(press(true));
    h.step();
    h.event(press(false));
    h.run_steps(2);
}

fn drag(h: &mut Harness<'_, State>, button: PointerButton, from: Pos2, to: &[Pos2]) {
    let press = |pos, pressed| Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE };
    h.event(Event::PointerMoved(from));
    h.event(press(from, true));
    h.step();
    let mut last = from;
    for &p in to {
        h.event(Event::PointerMoved(p));
        h.step();
        last = p;
    }
    h.event(press(last, false));
    h.run_steps(2);
}

#[test]
fn a_click_on_the_path_puts_the_cursor_and_the_timeline_takes_it() {
    let mut h = harness(Some(eight(0, SAMPLES)));
    let p = at(&h, 1500);
    click(&mut h, p);
    assert_eq!(h.state().ctx.get().1.cursor, Some(tick(1500)), "the nearest sample's time");
    assert_eq!(h.state().view.cursor(), Some(tick(1500)), "the timeline's view takes it");

    click(&mut h, pos2(SIZE[0] - 20.0, SIZE[1] - 20.0));
    assert_eq!(h.state().view.cursor(), Some(tick(1500)), "a click off the path leaves the cursor");

    h.state_mut().view.set_cursor(Some(tick(4000)));
    h.run_steps(2);
    assert_eq!(h.state().xy.shared().cursor, Some(tick(4000)), "and back: the view shows the timeline's cursor");
}

#[test]
fn the_pointer_marks_a_sample_and_another_view_skim_shows_as_a_ring() {
    let mut h = harness(Some(eight(0, SAMPLES)));
    h.hover_at(at(&h, 3000));
    h.run_steps(2);
    let skim = h.state().ctx.get().1.skim.expect("a skim");
    assert_eq!(skim.at, tick(3000));
    assert_eq!(h.state().view.skim_elsewhere(), Some(tick(3000)), "the timeline draws it");
    h.hover_at(pos2(SIZE[0] - 10.0, 10.0 + SIZE[1] / 2.0));
    h.run_steps(2);
    assert_eq!(h.state().ctx.get().1.skim, None, "off the path, the skim goes");

    let before = h.render().expect("render");
    h.state().ctx.update(|s| s.skim = Some(Skim { at: tick(4500), by: None })).expect("updates");
    h.run_steps(2);
    let after = h.render().expect("render");
    let ring = at(&h, 4500);
    let ppp = h.ctx.pixels_per_point();
    let changed: Vec<(u32, u32)> = (0..after.width())
        .flat_map(|x| (0..after.height()).map(move |y| (x, y)))
        .filter(|&(x, y)| after.get_pixel(x, y) != before.get_pixel(x, y))
        .collect();
    assert!(!changed.is_empty(), "the host's skim draws a ring");
    let far = changed
        .iter()
        .filter(|&&(x, y)| (x as f32 / ppp - ring.x).hypot(y as f32 / ppp - ring.y) > 10.0)
        .count();
    assert_eq!(far, 0, "only at the sample of its time");
}

#[test]
fn a_drag_along_the_path_scrubs_and_a_drag_off_it_pans() {
    let mut h = harness(Some(eight(0, SAMPLES)));
    let steps: Vec<Pos2> = (1..=10).map(|k| at(&h, 1000 + 30 * k)).collect();
    let from = at(&h, 1000);
    drag(&mut h, PointerButton::Primary, from, &steps);
    let cursor = h.state().view.cursor().expect("a scrub puts the cursor");
    assert!((cursor.0 - tick(1300).0).abs() <= MS, "{cursor:?} at sample 1300");

    let before = h.state().xy.transform().expect("shown");
    let empty = pos2(30.0, 30.0);
    drag(&mut h, PointerButton::Primary, empty, &[empty + vec2(25.0, 10.0), empty + vec2(50.0, 20.0)]);
    let after = h.state().xy.transform().expect("shown");
    let moved = after.to_screen(before.center());
    assert!(
        (moved[0] - 50.0).abs() < 1.0 && (moved[1] - 20.0).abs() < 1.0,
        "the world moves with the drag: {moved:?}"
    );
    assert_eq!(h.state().view.cursor(), Some(cursor), "a pan leaves the cursor");
}

#[test]
fn the_wheel_zooms_about_the_pointer_and_fit_shows_the_path_again() {
    let mut h = harness(Some(eight(0, SAMPLES)));
    let fitted = h.state().xy.transform().expect("fitted");
    let p = pos2(200.0, 150.0);
    let world = h.state().frame.expect("drawn").to_world(p);
    h.event(Event::PointerMoved(p));
    h.event(Event::MouseWheel {
        unit: MouseWheelUnit::Point,
        delta: vec2(0.0, 120.0),
        phase: TouchPhase::Move,
        modifiers: Modifiers::NONE,
    });
    h.run_steps(40);
    let zoomed = h.state().frame.expect("drawn");
    assert!(zoomed.transform.px_per_unit() > fitted.px_per_unit() * 1.5, "zoomed in");
    let stays = zoomed.to_screen(world);
    assert!((stays - p).length() < 1.0, "the point under the pointer stays: {stays:?}");

    h.get_by_label("Fit").click();
    h.run_steps(2);
    assert_eq!(h.state().xy.transform(), Some(fitted), "the Fit button fits the path again");
}

#[test]
fn with_no_path_the_fit_button_is_disabled() {
    let h = harness(None);
    assert!(h.get_by_label("Fit").accesskit_node().is_disabled());
}

#[test]
fn the_selection_draws_its_stretch_and_ghosts_their_paths() {
    let mut h = harness(Some(eight(0, SAMPLES)));
    let alone = h.state().xy.cost().points;
    let span = TickSpan::new(tick(2000), tick(3000)).expect("ordered");
    h.state_mut().view.select(Selection::range_only(span));
    h.run_steps(2);
    let with = h.state().xy.cost().points;
    assert!(with > alone, "the selected stretch draws over the path: {with} after {alone}");
    let accent = Theme::of(Mode::Light).colors.accent;
    let img = h.render().expect("render");
    let ppp = h.ctx.pixels_per_point();
    let p = at(&h, 2500);
    let lit = (-3..=3).flat_map(|dx| (-3..=3).map(move |dy| (dx, dy))).any(|(dx, dy)| {
        let (x, y) = ((p.x * ppp) as i32 + dx, (p.y * ppp) as i32 + dy);
        let c = img.get_pixel(x as u32, y as u32).0;
        c[0].abs_diff(accent.r()) < 12 && c[1].abs_diff(accent.g()) < 12 && c[2].abs_diff(accent.b()) < 12
    });
    assert!(lit, "the stretch is drawn in the accent");

    let ghosts = (1..=2).map(|v| XyLayer { name: format!("ghost {v}"), path: eight(v, SAMPLES) }).collect();
    h.state_mut().xy.set_ghosts(ghosts);
    h.run_steps(2);
    assert!(h.state().xy.cost().points > with, "the ghosts draw too");
}

/// An hour at 1 kHz with two ghosts of the same length draws within the budget, every path at a coarser step.
#[test]
fn an_hour_at_1_khz_draws_within_the_budget() {
    let n = 3_600_000;
    let mut h = harness(Some(eight(0, n)));
    let ghosts = (1..=2).map(|v| XyLayer { name: format!("ghost {v}"), path: eight(v, n) }).collect();
    h.state_mut().xy.set_ghosts(ghosts);
    h.run_steps(2);
    let cost = h.state().xy.cost();
    assert!(cost.points <= 3 * POINTS_MAX, "{} points", cost.points);
    assert!(cost.step_px > 1.0, "a coarser step: {}", cost.step_px);
}

#[test]
fn a_path_grown_in_place_traces_on_over_its_new_samples_only() {
    let mut h = harness(Some(eight(0, SAMPLES)));
    let fitted = h.state().xy.transform();
    let before = h.state().xy.cost();
    assert_eq!((before.traced_whole, before.traced_on), (0, 0), "an unchanged frame keeps its trace");
    let path = h.state_mut().xy.path_mut().expect("a path");
    for k in SAMPLES..SAMPLES + 200 {
        let p = figure_eight(0, k as u64);
        path.push(tick(k), p.x_m, p.y_m, Some(p.heading_rad)).expect("ascending");
    }
    h.step();
    let cost = h.state().xy.cost();
    assert_eq!(cost.traced_whole, 0, "nothing traced again whole");
    assert_eq!(cost.traced_on, 200, "only the new samples traced");
    assert_eq!(h.state().xy.transform(), fitted, "the view stays where it was");
    assert!(cost.points >= before.points, "{} points, {} before", cost.points, before.points);

    h.state_mut().xy.set_transform(fitted.expect("fitted").zoomed_about([0.0, 0.0], 2.0));
    h.step();
    assert_eq!(h.state().xy.cost().traced_whole, 1, "a zoom traces again whole");
    let same = h.state().xy.path().cloned();
    h.state_mut().xy.set_path(same);
    h.step();
    assert_eq!(h.state().xy.cost().traced_whole, 1, "a path set anew traces again whole");
}

/// Phosphor is switched on the view, its persistence beside it, and the host hears of each (TL-329).
#[test]
fn the_phosphor_switch_and_its_persistence_change_the_look() {
    let mut h = harness_with(Some(eight(0, SAMPLES)), Some(Beams::default()));
    assert_eq!(h.state().xy.look(), XyLook::default(), "lines, for ever");
    assert!(h.get_by_label("For ever").accesskit_node().is_disabled(), "lines do not fade");
    assert!(h.state().beams.as_ref().is_some_and(|b| b.0.is_empty()), "no light is drawn");

    h.get_by_label("Phosphor").click();
    h.run_steps(3);
    let on = XyLook { style: XyStyle::Phosphor, persistence: None };
    assert_eq!(h.state().looks, [on]);
    assert!(h.state().beams.as_ref().is_some_and(|b| !b.0.is_empty()), "the light is drawn");

    h.get_by_label("For ever").click();
    h.run_steps(3);
    let choice = eventfull_view::time_text::duration_of(1_000_000_000, 1_000_000_000).to_string();
    h.get_by_label(&choice).click();
    h.run_steps(3);
    let second = XyLook { persistence: Some(Nanos::new(1_000_000_000)), ..on };
    assert_eq!(h.state().looks, [on, second]);

    h.get_by_label("Phosphor").click();
    h.run_steps(3);
    assert_eq!(h.state().xy.look(), XyLook { style: XyStyle::Lines, ..second }, "lines keep the persistence");
    assert!(h.state().xy.beam().is_none(), "and no light");
}

/// The switch, the persistence and Fit are one piece: one height, side by side, and a switch that is on has no fill of
/// the selection's blue, which means "under way" (TL-329).
#[test]
fn the_controls_share_one_look_and_the_switch_on_is_not_blue() {
    let mut h = harness_with(Some(eight(0, SAMPLES)), Some(Beams::default()));
    h.get_by_label("Phosphor").click();
    h.run_steps(3);
    // the pointer away, so no segment draws hovered
    h.hover_at(pos2(SIZE[0] / 2.0, SIZE[1] - 20.0));
    h.run_steps(3);
    let [switch, glow, fit] = ["Phosphor", "For ever", "Fit"].map(|name| h.get_by_label(name).rect());
    for (left, right) in [(switch, glow), (glow, fit)] {
        assert_eq!((left.top(), left.bottom()), (right.top(), right.bottom()), "one height: {left:?} {right:?}");
        assert!((right.left() - left.right()).abs() < 2.0, "side by side: {left:?} {right:?}");
    }
    let node = h.get_by_label("Phosphor");
    assert_eq!(node.accesskit_node().toggled(), Some(egui::accesskit::Toggled::True), "it is on");
    let img = h.render().expect("render");
    let ppp = h.ctx.pixels_per_point();
    let blue = |rect: Rect| {
        let inner = rect.shrink(3.0);
        let (from, to) = (inner.min * ppp, inner.max * ppp);
        let all = (from.x as u32..to.x as u32).flat_map(|x| (from.y as u32..to.y as u32).map(move |y| (x, y)));
        let is_blue = |(x, y): &(u32, u32)| {
            let c = img.get_pixel(*x, *y).0;
            i32::from(c[2]) - i32::from(c[0]) > 40
        };
        all.filter(is_blue).count()
    };
    assert_eq!(blue(switch), 0, "no blue in the switch");
}

/// Without a GPU the switch is disabled and says why, and a saved phosphor look draws as lines (TL-329).
#[test]
fn without_a_gpu_the_phosphor_switch_says_why() {
    let mut h = harness(Some(eight(0, SAMPLES)));
    h.state_mut().xy.set_look(XyLook { style: XyStyle::Phosphor, persistence: None });
    h.run_steps(2);
    let switch = h.get_by_label("Phosphor");
    assert!(switch.accesskit_node().is_disabled());
    let at = switch.rect().center();
    assert!(h.state().xy.beam().is_none());
    assert!(h.state().xy.cost().points > 100, "the path draws all the same");
    h.hover_at(at);
    h.run_steps(90);
    assert!(h.query_by_label_contains("wgpu renderer").is_some(), "the tooltip says what it needs");
}

/// A still view adds no light; a path that grows adds only its new segments (TL-329).
#[test]
fn a_still_view_adds_no_light_and_a_live_one_only_its_new_segments() {
    let mut h = harness_with(Some(eight(0, SAMPLES)), Some(Beams::default()));
    h.state_mut().xy.set_look(XyLook { style: XyStyle::Phosphor, persistence: None });
    h.run_steps(5);
    let seen = |h: &Harness<'_, State>| h.state().beams.as_ref().and_then(|b| b.0.last().copied()).expect("drawn");
    let (version, segments) = seen(&h);
    assert!(segments > 100);
    h.run_steps(5);
    assert_eq!(seen(&h), (version, segments));
    let path = h.state_mut().xy.path_mut().expect("a path");
    for k in SAMPLES..SAMPLES + 50 {
        let p = figure_eight(0, k as u64);
        path.push(tick(k), p.x_m, p.y_m, Some(p.heading_rad)).expect("ascending");
    }
    h.run_steps(2);
    let (after, grown) = seen(&h);
    assert_eq!(after, version, "nothing is drawn again");
    assert!((1..=100).contains(&(grown - segments)), "{} new segments", grown - segments);
}
