//! The XY view (TL-150): a path in the plane linked to the timeline's view through a context, both ways.

use std::sync::Arc;

use egui::{Color32, Event, Modifiers, MouseWheelUnit, PointerButton, Pos2, Rect, TouchPhase, pos2, vec2};
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::{Harness, SnapshotOptions, SnapshotResults};
use eventfull_datagen::pose::figure_eight;
use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan};
use eventfull_timeline::phosphor::{BeamFrame, BeamKept, BeamProvider, GlassFrame};
use eventfull_timeline::theme::{Mode, Theme, contrast};
use eventfull_timeline::xy::{POINTS_MAX, XyFrame, XyLayer, XyNote, XyView};
use eventfull_view::xy::{Beam, XyGrid, XyGridLook, XyLook, XyModulation, XyPath, XyScreen, XyStyle, XyTransform, XyTube, YAxis};
use eventfull_view::{ManualPlayClock, PlayClock, Selection, Skim, Speed, ViewContext, ViewState, Window};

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
    /// The view's size.
    size: [f32; 2],
}

/// A provider that notes the beam of each frame it is given, its version and all its segments, then its glow and exposure, and
/// the glasses with the light spread in them.
#[derive(Default)]
struct Beams(Vec<(u64, u64)>, Vec<(Color32, f32)>, Vec<(GlassFrame, f32)>, f32);

impl BeamProvider for Beams {
    fn kept(&self, _: &Beam, _: Rect) -> BeamKept {
        BeamKept::Whole
    }

    fn beam(&mut self, frame: &BeamFrame<'_>) -> Option<egui::Shape> {
        self.0.push((frame.beam.version(), frame.beam.added()));
        self.1.push((frame.colour, frame.exposure));
        self.3 = frame.spread;
        None
    }

    fn glass(&mut self, frame: &GlassFrame) -> Option<egui::Shape> {
        self.2.push((*frame, self.3));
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
    harness_in(Mode::Light, path, beams)
}

fn harness_in(mode: Mode, path: Option<Arc<XyPath>>, beams: Option<Beams>) -> Harness<'static, State> {
    let clock = eventfull_samples::ns_clock().expect("clock");
    let ctx = ViewContext::new(clock.key());
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(6.0)).expect("window");
    let mut xy = XyView::new(&ctx, &clock);
    let mut view = ViewState::new(clock, window).expect("view");
    view.link(&ctx).expect("same clock");
    xy.set_path(path.map(|path| XyLayer { name: "run".to_owned(), path }));
    let theme = Theme::of(mode);
    let state = State { ctx, xy, view, frame: None, beams, looks: Vec::new(), size: SIZE };
    let mut h = cpu_harness().with_size(vec2(SIZE[0], SIZE[1])).with_step_dt(1.0 / 60.0).build_ui_state(
        move |ui, s: &mut State| {
            if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
                return;
            }
            let rect = Rect::from_min_size(Pos2::ZERO, s.size.into());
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
        source: egui::MouseWheelSource::Unknown,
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
    assert!(matches!(h.state().xy.notes()[..], [XyNote::Thinned(_)]), "thinned, and said so");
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
    let on = XyLook { style: XyStyle::Phosphor, persistence: None, ..XyLook::default() };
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
    let names = ["Tube", "Screen", "Grid", "Phosphor", "For ever", "Selection", "Fit"];
    let row = names.map(|name| h.get_by_label(name).rect());
    for (left, right) in row.into_iter().zip(row.into_iter().skip(1)) {
        assert_eq!((left.top(), left.bottom()), (right.top(), right.bottom()), "one height: {left:?} {right:?}");
        assert!((right.left() - left.right()).abs() < 2.0, "side by side: {left:?} {right:?}");
    }
    let switches = ["Phosphor", "Selection"].map(|name| h.get_by_label(name));
    for node in &switches {
        assert_eq!(node.accesskit_node().toggled(), Some(egui::accesskit::Toggled::True), "it is on");
    }
    let switches = switches.map(|node| node.rect());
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
    assert_eq!(switches.map(blue), [0, 0], "no blue in a switch");
}

/// Without a GPU the switch is disabled and says why, and a saved phosphor look draws as lines (TL-329).
#[test]
fn without_a_gpu_the_phosphor_switch_says_why() {
    let mut h = harness(Some(eight(0, SAMPLES)));
    h.state_mut()
        .xy
        .set_look(XyLook { style: XyStyle::Phosphor, persistence: None, ..XyLook::default() });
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
    h.state_mut()
        .xy
        .set_look(XyLook { style: XyStyle::Phosphor, persistence: None, ..XyLook::default() });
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

/// A circle of radius 1 about the origin: a constellation's four symbols at half its power each way.
fn circle() -> Arc<XyPath> {
    let mut p = XyPath::new(false);
    for k in 0..=360 {
        let (y, x) = f64::from(k).to_radians().sin_cos();
        p.push(Tick(i64::from(k) * MS), x, y, None).expect("ascending");
    }
    Arc::new(p)
}

/// A fit leaves the controls' row free: the path's top is in sight below it, and a click there takes its sample (TL-355).
#[test]
fn a_fitted_path_stays_clear_of_the_controls() {
    let mut h = harness(Some(circle()));
    let top = at(&h, 90);
    let row = h.get_by_label("Fit").rect();
    assert!(top.y > row.bottom(), "the path's top at {top:?}, the row at {row:?}");
    click(&mut h, top);
    assert_eq!(h.state().ctx.get().1.cursor, Some(tick(90)));
}

/// The colour drawn at `p`.
fn color_at(h: &mut Harness<'_, State>, p: Pos2) -> Color32 {
    let ppp = h.ctx.pixels_per_point();
    let img = h.render().expect("render");
    let [r, g, b, _] = img.get_pixel((p.x * ppp) as u32, (p.y * ppp) as u32).0;
    Color32::from_rgb(r, g, b)
}

/// A tube chosen from the menu lights the path in its colours for its own time; P7 is a flash over its afterglow (TL-355).
#[test]
fn a_tube_from_the_menu_lights_the_path_as_long_as_the_real_one() {
    let mut h = harness_with(Some(eight(0, SAMPLES)), Some(Beams::default()));
    h.get_by_label("Tube").click();
    h.run_steps(5);
    h.get_by_label("P7").click();
    h.run_steps(3);
    let p7 = XyLook::default().with_tube(XyTube::P7);
    assert_eq!(h.state().looks, [p7]);
    assert_eq!((p7.style, p7.persistence), (XyStyle::Phosphor, XyTube::P7.persistence()));
    let last = |h: &Harness<'_, State>, n: usize| {
        let seen = &h.state().beams.as_ref().expect("beams").1;
        seen[seen.len() - n..].to_vec()
    };
    let glow = |l: eventfull_view::xy::TubeLight| Color32::from_rgb(l.glow[0], l.glow[1], l.glow[2]);
    let [after, flash] = [XyTube::P7.light(), XyTube::P7.flash()].map(|l| glow(l.expect("a light")));
    assert_eq!(last(&h, 2), [(after, 1.0), (flash, 1.0)], "the flash over the afterglow");
    assert!(h.state().xy.flash().is_some());

    h.get_by_label("P31").click();
    h.run_steps(3);
    let bright = (glow(XyTube::P31.light().expect("a light")), XyTube::P31.brightness());
    assert_eq!(last(&h, 2), [bright, bright], "one light a frame, brighter");
    assert!(h.state().xy.flash().is_none(), "the flash is gone");
}

/// A tube's light stays visible on the light theme: its screen is dark, and the path's own colour keeps the theme's (TL-355).
#[test]
fn a_tube_brings_its_dark_screen_to_the_light_theme() {
    let mut h = harness_with(Some(eight(0, SAMPLES)), Some(Beams::default()));
    let corner = pos2(14.0, SIZE[1] - 14.0);
    let own = XyLook { style: XyStyle::Phosphor, ..XyLook::default() };
    h.state_mut().xy.set_look(own);
    h.run_steps(2);
    assert_eq!(color_at(&mut h, corner), Theme::of(Mode::Light).colors.bg);
    h.state_mut().xy.set_look(own.with_tube(XyTube::P1));
    h.run_steps(2);
    assert_eq!(color_at(&mut h, corner), Theme::of(Mode::Dark).colors.bg);
    let light = Theme::of(Mode::Light);
    assert_eq!(h.state().xy.screen_theme(&light, true).mode, Mode::Dark);
    assert_eq!(
        h.state().xy.screen_theme(&light, false),
        light,
        "without a GPU the path draws as lines on the theme"
    );
}

/// While the timeline's view plays and draws nothing, the XY view moves its cursor at each frame of its own and asks for
/// the next, until play stops.
#[test]
fn a_play_moves_the_cursor_without_a_frame_of_the_timeline() {
    let mut h = harness(Some(eight(0, SAMPLES)));
    let time = ManualPlayClock::new();
    let clock: Arc<dyn PlayClock> = Arc::new(time.clone());
    let run = TickSpan::new(tick(0), tick(3000)).expect("a span");
    let view = &mut h.state_mut().view;
    view.set_cursor(Some(tick(1000)));
    view.transport_mut().play(Speed::FORWARD);
    view.advance(&clock, Some(run)).expect("plays");
    h.step();
    for k in [1250, 1500] {
        time.step(FloatSecs::of(0.25));
        h.step();
        assert_eq!(h.state().xy.cursor(), Some(tick(k)));
        assert!(h.ctx.has_requested_repaint(), "the next frame follows");
    }
    time.step(FloatSecs::of(60.0));
    h.run();
    assert_eq!(h.state().xy.cursor(), Some(tick(3000)), "at rest where play stops");
}

/// Switched off, the outline of the selected stretch goes; the selection and the cursor's dot stay (TL-361).
#[test]
fn the_selection_switch_takes_the_outline_away_alone() {
    let mut h = harness(Some(eight(0, SAMPLES)));
    h.state_mut().xy.set_look(XyLook { screen: XyScreen::Black, ..XyLook::default() });
    let span = TickSpan::new(tick(2000), tick(3000)).expect("ordered");
    h.state_mut().view.select(Selection::range_only(span));
    let cursor = at(&h, 1000);
    click(&mut h, cursor);
    h.hover_at(pos2(20.0, 20.0));
    h.run_steps(2);
    let ground = color_at(&mut h, pos2(14.0, SIZE[1] - 14.0));
    assert_eq!(ground, Color32::BLACK);
    // one point beside the path: the thick outline covers it, the thin path does not
    let accent_pixels = |h: &mut Harness<'_, State>| {
        let accent = h.state().xy.screen_theme(&Theme::of(Mode::Light), false).colors.accent;
        let img = h.render().expect("render");
        img.pixels().filter(|p| p.0[..3] == accent.to_array()[..3]).count()
    };
    let with = accent_pixels(&mut h);
    let points = h.state().xy.cost().points;
    h.get_by_label("Selection").click();
    h.run_steps(3);
    h.hover_at(pos2(20.0, 20.0));
    h.run_steps(3);
    let without = accent_pixels(&mut h);
    assert!(without > 10 && without * 4 < with, "the dot alone is left: {without} of {with}");
    assert!(h.state().xy.cost().points < points, "the stretch is not traced");
    let state = h.state();
    assert_eq!(state.looks.iter().map(|l| l.selection).collect::<Vec<_>>(), [false]);
    assert_eq!(state.xy.shared().selection.range(), Some(span), "the selection stays");
}

/// A screen from the menu is the ground of lines and of light, on either theme, and Glass lays over it (TL-361).
#[test]
fn a_screen_from_the_menu_is_the_ground_of_lines_too() {
    let mut h = harness_with(Some(eight(0, SAMPLES)), Some(Beams::default()));
    h.get_by_label("Screen").click();
    h.run_steps(5);
    h.get_by_label("Blue filter").click();
    h.run_steps(3);
    let blue = XyLook { screen: XyScreen::Blue, ..XyLook::default() };
    assert_eq!(h.state().looks, [blue]);
    let ground = XyScreen::Blue.ground().map(|[r, g, b]| Color32::from_rgb(r, g, b)).expect("a face");
    assert_eq!(color_at(&mut h, pos2(14.0, SIZE[1] - 14.0)), ground);
    assert!(h.state().beams.as_ref().expect("beams").2.is_empty(), "a flat screen has no glass");
    h.get_by_label("Glass strength").focus();
    h.run_steps(2);
    for _ in 0..2 {
        h.key_press(egui::Key::ArrowRight);
        h.run_steps(3);
    }
    assert_eq!(h.state().looks.last(), Some(&XyLook { glass: 50, ..blue }));
    let last = |h: &Harness<'_, State>| *h.state().beams.as_ref().expect("beams").2.last().expect("a glass");
    let (glass, _) = last(&h);
    assert!(
        glass.corner_px == 10.0 && glass.shade > 0.1 && glass.edge == Theme::of(Mode::Light).colors.surface,
        "{glass:?}"
    );
    let look = |screen| XyLook { screen, glass: 50, ..XyLook::default().with_tube(XyTube::P7) };
    for (screen, spread) in [(XyScreen::Blue, 0.5), (XyScreen::P4, 0.0)] {
        h.state_mut().xy.set_look(look(screen));
        h.run_steps(2);
        assert_eq!(last(&h).1, spread, "a dark trace on a pale screen does not spread: {screen:?}");
    }
}

/// Every tube on every screen, as light and as lines, on both themes: path, light, inks and cursor stand out from the
/// ground (TL-361).
#[test]
fn every_tube_on_every_screen_is_readable() {
    let ctx = ViewContext::new(eventfull_samples::ns_clock().expect("clock").key());
    let mut xy = XyView::new(&ctx, &eventfull_samples::ns_clock().expect("clock"));
    let mut faint = Vec::new();
    for mode in [Mode::Light, Mode::Dark] {
        for screen in XyScreen::ALL {
            for tube in XyTube::ALL {
                for style in [XyStyle::Lines, XyStyle::Phosphor] {
                    xy.set_look(XyLook { screen, tube, style, ..XyLook::default() });
                    let theme = Theme::of(mode);
                    let c = xy.screen_theme(&theme, true).colors;
                    let least = [
                        ("path", c.ink2, 4.5),
                        ("grid", c.ink2, 4.5),
                        ("labels", c.ink3, 3.0),
                        ("legend", c.ink2, 4.5),
                        ("ghosts", c.ink4, 1.8),
                        ("skim", c.ink, 6.0),
                        ("cursor", c.accent, 3.0),
                        ("glow", c.beam, 3.0),
                        ("core", c.beam_hot, 4.5),
                    ];
                    faint.extend(least.into_iter().filter(|(_, ink, least)| contrast(*ink, c.bg) < *least).map(|(name, ink, least)| {
                        format!("{name} {:.2} < {least}: {tube:?} on {screen:?}, {style:?}, {mode:?}", contrast(ink, c.bg))
                    }));
                }
            }
        }
    }
    assert!(faint.is_empty(), "{} faint:\n{}", faint.len(), faint.join("\n"));
}

/// As the tube, a look draws in the theme's own colours or in the tube's on the dark theme's, no shade changed (TL-361).
#[test]
fn as_the_tube_every_colour_is_the_tube_s_own() {
    let clock = eventfull_samples::ns_clock().expect("clock");
    let mut xy = XyView::new(&ViewContext::new(clock.key()), &clock);
    let light = Theme::of(Mode::Light);
    for tube in XyTube::ALL {
        xy.set_look(XyLook { style: XyStyle::Phosphor, tube, ..XyLook::default() });
        let mut want = light;
        if let Some(l) = tube.light() {
            let rgb = |[r, g, b]: [u8; 3]| Color32::from_rgb(r, g, b);
            want = Theme { mode: Mode::Dark, colors: Theme::of(Mode::Dark).colors, ..light };
            (want.colors.beam, want.colors.beam_hot) = (rgb(l.glow), rgb(l.hot));
        }
        assert_eq!(xy.screen_theme(&light, true), want, "{tube:?}");
        assert_eq!(xy.screen_theme(&light, false), light, "{tube:?} without a GPU");
    }
}

/// Without a GPU the tubes are off and say why; the grids need none (TL-355).
#[test]
fn without_a_gpu_the_tubes_say_why_and_the_grids_work() {
    let mut h = harness(Some(eight(0, SAMPLES)));
    let tube = h.get_by_label("Tube");
    assert!(tube.accesskit_node().is_disabled());
    let at = tube.rect().center();
    h.get_by_label("Grid").click();
    h.run_steps(5);
    h.get_by_label("Scope").click();
    h.run_steps(3);
    assert_eq!(h.state().looks, [XyLook::default().with_grid(XyGrid::Scope)]);
    assert!(
        h.state().xy.grid().labels.iter().any(|l| l.text.ends_with("/div")),
        "{:?}",
        h.state().xy.grid().labels
    );
    h.key_press(egui::Key::Escape);
    h.run_steps(5);
    h.hover_at(at);
    h.run_steps(90);
    assert!(h.query_by_label_contains("wgpu renderer").is_some(), "the tooltip says what it needs");
}

/// Without a GPU a screen still is the ground of the lines; its glass is off and says why (TL-361).
#[test]
fn without_a_gpu_a_screen_works_and_its_glass_says_why() {
    let mut h = harness(Some(eight(0, SAMPLES)));
    h.get_by_label("Screen").click();
    h.run_steps(5);
    h.get_by_label("P4 bare").click();
    h.run_steps(3);
    assert_eq!(h.state().looks, [XyLook { screen: XyScreen::P4, ..XyLook::default() }]);
    let glass = h.get_by_label("Glass strength");
    assert!(glass.accesskit_node().is_disabled());
    let at = glass.rect().center();
    h.hover_at(at);
    h.run_steps(90);
    assert!(h.query_by_label_contains("Glass is drawn on the GPU").is_some(), "the tooltip says what it needs");
}

/// The strength slider draws the grid stronger, and at Off not at all (TL-355).
#[test]
fn the_strength_of_a_grid_goes_from_off_to_full() {
    let mut h = harness(Some(eight(0, SAMPLES)));
    h.state_mut().xy.set_look(XyLook::default().with_grid(XyGrid::Lines));
    h.run_steps(2);
    h.get_by_label("Grid").click();
    h.run_steps(5);
    h.get_by_label("Grid strength").focus();
    h.run_steps(2);
    let mut strengths = Vec::new();
    for key in [
        egui::Key::ArrowRight,
        egui::Key::ArrowLeft,
        egui::Key::ArrowLeft,
        egui::Key::ArrowLeft,
    ] {
        h.key_press(key);
        h.run_steps(3);
        strengths.push(h.state().xy.look().grid.strength);
    }
    assert_eq!(strengths, [75, 50, 25, 0]);
    assert!(h.state().xy.grid().lines.is_empty(), "off lays out nothing");
}

/// The handle scales the decision grid as it is dragged, the look takes it at the end, a double-click fits it again (TL-355).
#[test]
fn the_handle_scales_a_constellation_and_a_double_click_fits_it() {
    let mut h = harness(Some(circle()));
    let grid = XyGridLook {
        modulation: XyModulation::Qpsk,
        ..XyLook::default().with_grid(XyGrid::Constellation).grid
    };
    h.state_mut().xy.set_look(XyLook { grid, ..XyLook::default() });
    h.run_steps(2);
    let frame = h.state().frame.expect("drawn");
    let handle = |h: &Harness<'_, State>| {
        let p = h.state().xy.grid().handle.expect("a handle");
        frame.rect.center() + vec2(p[0], p[1])
    };
    let fitted = frame.to_world(handle(&h));
    assert!(
        (fitted[0] - core::f64::consts::FRAC_1_SQRT_2).abs() < 0.01,
        "fitted to the circle's power: {fitted:?}"
    );

    let to = frame.to_screen([0.9, 0.9]);
    let from = handle(&h);
    drag(&mut h, PointerButton::Primary, from, &[from + vec2(12.0, -12.0), to]);
    let level = h.state().xy.look().grid.level.expect("set by hand");
    assert!((level - 0.9).abs() < 0.01, "{level}");
    assert_eq!(h.state().looks.len(), 1, "told once, at the end");
    assert!((handle(&h) - to).length() < 1.0, "the handle stays under the pointer");
    assert_eq!(h.state().view.cursor(), None, "the path under it takes nothing");

    click(&mut h, to);
    click(&mut h, to);
    assert_eq!(h.state().xy.look().grid.level, None);
    assert!((frame.to_world(handle(&h))[0] - fitted[0]).abs() < 1e-3, "fitted again");
}

/// Grid lines take one pixel each at any zoom: none is blurred over two (TL-355).
#[test]
fn a_grid_line_is_one_pixel_wide_at_any_zoom() {
    let mut h = harness(None);
    h.state_mut().xy.set_look(XyLook {
        grid: XyGridLook { strength: 100, ..XyLook::default().with_grid(XyGrid::Lines).grid },
        ..XyLook::default()
    });
    h.run_steps(2);
    let start = h.state().xy.transform().expect("shown");
    let bg = Theme::of(Mode::Light).colors.bg;
    let ppp = h.ctx.pixels_per_point();
    for k in 0..6 {
        h.state_mut().xy.set_transform(start.zoomed_about([31.3, 17.9], 1.0 + 0.137 * f64::from(k)));
        h.run_steps(2);
        let img = h.render().expect("render");
        let mid = h.state().frame.expect("drawn").rect.center();
        let (mut xs, mut ys) = (Vec::new(), Vec::new());
        for l in &h.state().xy.grid().lines {
            if l.from[0] == l.to[0] {
                xs.push(mid.x + l.from[0]);
            } else {
                ys.push(mid.y + l.from[1]);
            }
        }
        ys.sort_by(f32::total_cmp);
        let gap = ys.windows(2).find(|w| w[0] > SIZE[1] / 3.0).expect("two lines below the controls");
        let row = (f32::midpoint(gap[0], gap[1]) * ppp) as u32;
        let shown = xs.iter().filter(|x| (1.0..SIZE[0] - 1.0).contains(*x)).count();
        let edge = ppp as u32;
        // the labels of y stand in the last 64 points
        let to = ((SIZE[0] - 64.0) * ppp) as u32;
        let drawn: Vec<u32> = (edge..to)
            .filter(|x| {
                let [r, g, b, _] = img.get_pixel(*x, row).0;
                Color32::from_rgb(r, g, b) != bg
            })
            .collect();
        assert!(!drawn.is_empty() && drawn.len() <= shown, "{} pixels for {shown} lines: {drawn:?}", drawn.len());
        assert!(drawn.windows(2).all(|w| w[1] - w[0] > 4), "each line one pixel: {drawn:?}");
    }
}

/// Every grid as it looks under a path, in both themes (TL-355).
#[test]
fn every_grid_under_a_path() {
    let mut all = SnapshotResults::new();
    for (mode, theme) in [(Mode::Light, "light"), (Mode::Dark, "dark")] {
        for kind in XyGrid::ALL.into_iter().filter(|k| *k != XyGrid::None) {
            let mut h = harness_in(mode, Some(circle()), None);
            h.state_mut().xy.set_units("V", "V");
            h.state_mut().xy.set_look(XyLook::default().with_grid(kind));
            h.run_steps(3);
            let name = format!("xy_grid_{}_{theme}", kind.name().to_lowercase());
            h.snapshot_options(&name, &SnapshotOptions::new().threshold(1.0).max_failed_pixels(40));
            all.extend_harness(&mut h);
        }
    }
}

/// The menus of tubes, of screens and of grids open, in both themes (TL-355, TL-361).
#[test]
fn the_menus_show_a_picture_of_each_choice() {
    let mut all = SnapshotResults::new();
    for (mode, theme) in [(Mode::Light, "light"), (Mode::Dark, "dark")] {
        for menu in ["Tube", "Screen", "Grid"] {
            let mut h = harness_in(mode, Some(circle()), Some(Beams::default()));
            h.ctx.set_theme(if mode == Mode::Dark {
                egui::Theme::Dark
            } else {
                egui::Theme::Light
            });
            let look = XyLook::default().with_tube(XyTube::P7).with_grid(XyGrid::Constellation);
            h.state_mut().xy.set_look(look);
            h.run_steps(2);
            h.get_by_label(menu).click();
            // the menu has faded in and the pointer rests on nothing
            h.run_steps(2);
            h.hover_at(pos2(20.0, SIZE[1] - 20.0));
            h.run_steps(40);
            let name = format!("xy_menu_{}_{theme}", menu.to_lowercase());
            h.snapshot_options(&name, &SnapshotOptions::new().threshold(1.0).max_failed_pixels(40));
            all.extend_harness(&mut h);
        }
    }
}

/// In a narrow view the switch and Fit show as pictures, and every control stays in the view, in one row (TL-355).
#[test]
fn a_narrow_view_keeps_every_control_in_its_row() {
    let mut h = harness_with(Some(circle()), Some(Beams::default()));
    let controls = ["Tube", "Screen", "Grid", "Phosphor", "For ever", "Selection", "Fit"];
    let widths = |h: &Harness<'_, State>| controls.map(|name| h.get_by_label(name).rect());
    let wide = widths(&h);
    h.state_mut().size = [200.0, 160.0];
    h.run_steps(3);
    let narrow = widths(&h);
    for (w, n) in wide.iter().zip(&narrow) {
        assert!(n.left() >= 0.0 && n.right() <= 200.0, "in the view: {n:?}");
        assert_eq!(n.y_range(), w.y_range(), "one row");
    }
    assert!(narrow[3].width() < wide[3].width() / 2.0, "a picture for the word: {:?}", narrow[3]);
    let fit = narrow[6].center();
    h.state_mut().xy.set_transform(XyTransform::new([9.0, 9.0], 3.0, YAxis::Up).expect("finite"));
    h.run_steps(1);
    click(&mut h, fit);
    assert_ne!(h.state().xy.transform().expect("shown").center(), [9.0, 9.0], "Fit works as a picture");
}
