//! A host that colours its projects (TRK-22): two attached projects kept apart each get a band of their own colour
//! at their lane's head and inside its source badge; a project the host leaves uncoloured draws as today.

use egui::{Color32, Rect, vec2};
use egui_kittest::{Harness, SnapshotOptions};
use eventfull_core::ProjectId;
use eventfull_samples::references::AttachedPair;
use eventfull_store::LaneTrack;
use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan};
use eventfull_timeline::theme::{Mode, Theme};
use eventfull_timeline::widget::{ColourHook, Frame, Timeline};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::{LayoutOwned, ViewState, Window};

use crate::cpu_harness;

const WIDTH: f32 = 1200.0;
const HIGH: f32 = 420.0;

const A_COLOUR: Color32 = Color32::from_rgb(220, 60, 40);
const B_COLOUR: Color32 = Color32::from_rgb(40, 120, 220);

struct S {
    pair: AttachedPair,
    timeline: Option<Timeline>,
    view: ViewState,
    layout: LayoutOwned,
}

impl S {
    fn timeline(&self) -> &Timeline {
        self.timeline.as_ref().expect("a timeline")
    }
}

/// The host's colours: pass a red, pass b blue; every other project uncoloured.
fn colours(a: ProjectId, b: ProjectId) -> ColourHook {
    Box::new(move |id| {
        if id == a {
            Some(A_COLOUR)
        } else if id == b {
            Some(B_COLOUR)
        } else {
            None
        }
    })
}

/// The pair's comparison in a timeline, both attached projects kept apart and coloured.
fn harness() -> Harness<'static, S> {
    let pair = AttachedPair::new().expect("sample");
    let clock = eventfull_samples::ns_clock().expect("clock");
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(0.4)).expect("window");
    let mut layout = LayoutOwned::new("project_colours");
    assert!(layout.set_apart(pair.a, true) && layout.set_apart(pair.b, true));
    let s = S {
        pair,
        timeline: None,
        view: ViewState::new(clock, window).expect("view"),
        layout,
    };
    let theme = Theme::of(Mode::Light);
    cpu_harness().with_size(vec2(WIDTH, HIGH)).with_step_dt(1.0 / 60.0).build_ui_state(
        move |ui, s: &mut S| {
            if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
                return;
            }
            let timeline = s.timeline.get_or_insert_with(|| {
                let mut t = Timeline::new(std::sync::Arc::clone(&s.pair.store), ui.ctx(), &s.view);
                t.set_project_colours(Some(colours(s.pair.a, s.pair.b)));
                t
            });
            let rect = Rect::from_min_size(ui.min_rect().min, vec2(WIDTH, HIGH));
            let frame = Frame {
                title: "project_colours",
                clock_name: "host · 1 ns",
                markers: &[],
                run: TickSpan::new(Tick(0), Tick(400_000_000)),
                narrow_ruler: NarrowRuler::AsSet,
            };
            timeline.show(ui, rect, &theme, &mut s.view, &mut s.layout, &frame, None).expect("a frame");
        },
        s,
    )
}

fn settle(h: &mut Harness<'_, S>) {
    for _ in 0..12 {
        h.step();
        if h.state_mut().timeline.as_mut().is_some_and(|t| t.settled()) {
            h.step();
            return;
        }
    }
    panic!("the timeline did not settle");
}

/// Each attached project's lane gets a band of its own colour at its head, flush with its left edge, inside the
/// lane's own head; the two lanes' bands never touch each other's project.
#[test]
fn each_projects_lane_gets_its_own_coloured_band() {
    let mut h = harness();
    settle(&mut h);
    let s = h.state();
    let t = s.timeline();
    let (a, b) = (LaneTrack::apart(s.pair.frames, s.pair.a), LaneTrack::apart(s.pair.frames, s.pair.b));
    let head_a = t.head_rect(a).expect("a's lane");
    let head_b = t.head_rect(b).expect("b's lane");
    let (band_a, colour_a) = t.project_band(a).expect("a's band");
    let (band_b, colour_b) = t.project_band(b).expect("b's band");
    assert_eq!(colour_a, A_COLOUR, "pass a's own colour");
    assert_eq!(colour_b, B_COLOUR, "pass b's own colour");
    assert!(head_a.contains_rect(band_a), "a's band inside a's head: {band_a:?} in {head_a:?}");
    assert!(head_b.contains_rect(band_b), "b's band inside b's head: {band_b:?} in {head_b:?}");
    assert!((band_a.left() - head_a.left()).abs() < 0.5, "a's band flush with its head's left edge");
    assert!((band_b.left() - head_b.left()).abs() < 0.5, "b's band flush with its head's left edge");
}

/// A project the host leaves uncoloured draws no band: the host's own project, never kept apart here, has none.
#[test]
fn a_project_the_host_leaves_uncoloured_has_no_band() {
    let mut h = harness();
    settle(&mut h);
    let s = h.state();
    let t = s.timeline();
    let host_lane = LaneTrack::of(s.pair.frames);
    assert!(t.project_band(host_lane).is_none(), "the merged lane keeps no project of its own, so no band");
}

/// Each project's own lane head, with its band, in both themes: a's row above b's regardless of which the layout
/// happened to draw on top (the pair's two projects get a fresh id each run, so their on-screen order is not fixed).
#[test]
fn project_bands_look() {
    const CELL: (u32, u32) = (260, 40);
    let mut board = image::RgbaImage::new(2 * CELL.0, 2 * CELL.1);
    for (column, mode) in (0u32..).zip([Mode::Light, Mode::Dark]) {
        let pair = AttachedPair::new().expect("sample");
        let clock = eventfull_samples::ns_clock().expect("clock");
        let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(0.4)).expect("window");
        let mut layout = LayoutOwned::new("project_colours_look");
        assert!(layout.set_apart(pair.a, true) && layout.set_apart(pair.b, true));
        let s = S {
            pair,
            timeline: None,
            view: ViewState::new(clock, window).expect("view"),
            layout,
        };
        let theme = Theme::of(mode);
        let mut h = cpu_harness().with_size(vec2(WIDTH, HIGH)).with_step_dt(1.0 / 60.0).build_ui_state(
            move |ui, s: &mut S| {
                if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
                    return;
                }
                ui.ctx().set_theme(if mode == Mode::Dark {
                    egui::Theme::Dark
                } else {
                    egui::Theme::Light
                });
                let timeline = s.timeline.get_or_insert_with(|| {
                    let mut t = Timeline::new(std::sync::Arc::clone(&s.pair.store), ui.ctx(), &s.view);
                    t.set_project_colours(Some(colours(s.pair.a, s.pair.b)));
                    t
                });
                let rect = Rect::from_min_size(ui.min_rect().min, vec2(WIDTH, HIGH));
                let frame = Frame {
                    title: "project_colours_look",
                    clock_name: "host · 1 ns",
                    markers: &[],
                    run: TickSpan::new(Tick(0), Tick(400_000_000)),
                    narrow_ruler: NarrowRuler::AsSet,
                };
                timeline.show(ui, rect, &theme, &mut s.view, &mut s.layout, &frame, None).expect("a frame");
            },
            s,
        );
        settle(&mut h);
        let frames = h.state().pair.frames;
        let (pa, pb) = (h.state().pair.a, h.state().pair.b);
        let (a, b) = (LaneTrack::apart(frames, pa), LaneTrack::apart(frames, pb));
        let t = h.state().timeline();
        let heads = [t.head_rect(a), t.head_rect(b)];
        let frame = h.render().expect("render");
        for (row, head) in (0u32..).zip(heads) {
            let head = head.expect("its head");
            #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a rect on screen")]
            let (x, y, w, tall) = (head.min.x as u32, head.min.y as u32, head.width() as u32, head.height() as u32);
            let cut = image::imageops::crop_imm(&frame, x, y, w.min(CELL.0), tall.min(CELL.1)).to_image();
            image::imageops::replace(&mut board, &cut, i64::from(column * CELL.0), i64::from(row * CELL.1));
        }
    }
    let options = SnapshotOptions::new().threshold(1.0).max_failed_pixels(40);
    egui_kittest::image_snapshot_options(&board, "project_bands", &options);
}
