//! Orientations as turned models (TL-390), read back in pixels: a model points where the axes point, a name shows the app's
//! model or the built-in one, many lanes go in one pass, a frame at rest draws and uploads nothing, the kept pictures stay
//! under their bound, and new lanes on a new graphics device show the same models.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use egui::{Color32, Pos2, Rect, pos2, vec2};
use egui_kittest::Harness;
use egui_wgpu::RenderState;
use eventfull_core::TrackId;
use eventfull_gpu::{GpuLanes, MODEL_BYTES_MAX, Mesh, Model, ModelRefused, ModelStats, Scene};
use eventfull_orientation::{FormOwned, OrientationOwned, SourceOwned, TrackOrientationsOwned, Turn};
use eventfull_samples::attitude::{AttitudeTracks, turn_at, write_attitude};
use eventfull_samples::store::SampleStore;
use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan};
use eventfull_timeline::models::ModelAsk;
use eventfull_timeline::surface::SurfaceProvider;
use eventfull_timeline::theme::{self, Theme};
use eventfull_timeline::widget::{Frame, Timeline};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::icons::{IconRecorder, IconRect, IconShape, IconStyle, LaneForm, Rgba, paint_axes};
use eventfull_view::{LayoutOwned, ViewState, Viewport, Window};
use ve_view3d::glam::Vec3;

use crate::gpu_harness;

const SIDE: f32 = 160.0;
const SQUARE: Rect = Rect {
    min: Pos2 { x: 8.0, y: 8.0 },
    max: Pos2 { x: 8.0 + SIDE, y: 8.0 + SIDE },
};
const RED: Color32 = Color32::from_rgb(230, 0, 0);
/// Two directions on screen nearer than this, in radians, are one.
const NEAR: f32 = 0.06;
const SIZE: [f32; 2] = [1200.0, 500.0];
/// The ticks of the tumble.
const TUMBLE: i64 = 10_000_000_000;

/// What a frame shows: the models' names, how each is turned and where.
type Asked = Vec<(String, Turn, Rect)>;

/// Lanes on a graphics device of their own, and the models each of their frames shows.
struct Shown {
    lanes: Rc<RefCell<Option<GpuLanes>>>,
    asked: Rc<RefCell<Asked>>,
    /// The track the models are asked for.
    track: Rc<Cell<TrackId>>,
    harness: Harness<'static>,
    render_state: RenderState,
}

impl Shown {
    fn new() -> Self {
        let (builder, render_state) = gpu_harness::<()>();
        let (lanes, asked): (Rc<RefCell<Option<GpuLanes>>>, Rc<RefCell<Asked>>) = (Rc::default(), Rc::default());
        let track = Rc::new(Cell::new(TrackId(1)));
        let (own, ask, state) = (Rc::clone(&lanes), Rc::clone(&asked), render_state.clone());
        let of = Rc::clone(&track);
        let mut harness = builder.with_size(vec2(SIDE + 16.0, SIDE + 16.0)).build_ui(move |ui| {
            let mut own = own.borrow_mut();
            let lanes = own.get_or_insert_with(|| GpuLanes::new(ui.ctx(), Some(&state)).expect("a wgpu render state"));
            let models = lanes.models().expect("models");
            for (name, turn, rect) in ask.borrow().iter() {
                let shape = models.model(&ModelAsk { track: of.get(), name, turn: *turn, rect: *rect });
                ui.painter().extend(shape);
            }
            models.draw();
        });
        harness.step();
        Self { lanes, asked, track, harness, render_state }
    }

    fn set(&self, name: &str, model: Option<Model>) -> Result<(), ModelRefused> {
        self.lanes.borrow_mut().as_mut().expect("made by the first frame").set_model(name, model)
    }

    /// The frame of the model called `name` turned by `turn`.
    fn one(&mut self, name: &str, turn: Turn) -> image::RgbaImage {
        *self.asked.borrow_mut() = vec![(name.to_owned(), turn, SQUARE)];
        self.harness.step();
        self.harness.render().expect("a picture")
    }

    fn set_track(&self, track: TrackId, model: Option<Model>) -> Result<(), ModelRefused> {
        self.lanes.borrow_mut().as_mut().expect("made by the first frame").set_track_model(track, model)
    }

    /// [Self::one] asked for track `track`.
    fn of_track(&mut self, track: TrackId, name: &str, turn: Turn) -> image::RgbaImage {
        self.track.set(track);
        self.one(name, turn)
    }

    fn stats(&self) -> ModelStats {
        self.lanes.borrow().as_ref().expect("made by the first frame").model_stats()
    }

    fn bytes(&self) -> u64 {
        self.lanes.borrow().as_ref().expect("made by the first frame").model_bytes()
    }
}

fn turn([w, x, y, z]: [f64; 4]) -> Turn {
    Turn { w, x, y, z }
}

/// A box of `half` around `middle`.
fn cuboid(middle: Vec3, half: Vec3, colour: Color32) -> Mesh {
    let corner = |k: u8| middle + half * Vec3::new(sign(k & 1), sign(k & 2), sign(k & 4));
    let sides = [[0, 1, 3, 2], [4, 5, 7, 6], [0, 1, 5, 4], [2, 3, 7, 6], [0, 2, 6, 4], [1, 3, 7, 5]];
    let triangles = sides.iter().flat_map(|[a, b, c, d]| [[*a, *b, *c], [*a, *c, *d]]).collect();
    Mesh::single_face((0..8).map(corner).collect(), Vec::new(), triangles, colour)
}

fn sign(bit: u8) -> f32 {
    if bit == 0 { -1.0 } else { 1.0 }
}

/// A red box at the nose and a blue one as far behind.
fn dumbbell() -> Model {
    let end = |x, colour| cuboid(Vec3::new(x, 0.0, 0.0), Vec3::splat(0.12), colour);
    Model::new(Scene {
        meshes: vec![end(1.0, RED), end(-1.0, Color32::from_rgb(0, 0, 230))],
        lines: Vec::new(),
    })
}

/// Whether a pixel is of a red face, however it is lit.
fn is_red(p: &image::Rgba<u8>) -> bool {
    p[0] > 40 && p[1] < p[0] / 3 && p[2] < p[0] / 3
}

/// The middle of the red pixels, from the middle of the square; none where there are none.
fn red_at(picture: &image::RgbaImage) -> Option<egui::Vec2> {
    let red: Vec<_> = picture
        .enumerate_pixels()
        .filter(|(_, _, p)| is_red(p))
        .map(|(x, y, _)| pos2(x as f32 + 0.5, y as f32 + 0.5))
        .collect();
    let sum = red.iter().fold(egui::Vec2::ZERO, |sum, p| sum + p.to_vec2());
    (!red.is_empty()).then(|| sum / red.len() as f32 - SQUARE.center().to_vec2())
}

/// Where the axes' nose ends on screen, from the middle of the square; none where it points at the eye or away.
fn axes_nose(turn: Turn) -> Option<egui::Vec2> {
    let none = Rgba::rgb(0, 0, 0);
    let style = IconStyle {
        colour: none,
        value: none,
        ink: none,
        faint: none,
        background: none,
        axes: [none; 3],
        line_px: 1.0,
        hairline_px: 1.0,
        at_cursor: false,
        beside: None,
    };
    let mut r = IconRecorder::default();
    paint_axes(&mut r, turn, IconRect::square([0.0, 0.0], SIDE), &style);
    // the arrowhead is the one polygon, its tip first
    r.shapes.iter().find_map(|s| match s {
        IconShape::Polygon(points, _) => points.first().map(|p| vec2(p[0], p[1])),
        _ => None,
    })
}

#[test]
fn a_model_points_where_the_axes_point() {
    let mut shown = Shown::new();
    shown.set("nose", Some(dumbbell())).expect("a model");
    let mut told = 0;
    for k in 0..16 {
        let turn = turn(turn_at(k * TUMBLE / 16));
        let picture = shown.one("nose", turn);
        let Some(axes) = axes_nose(turn) else { continue };
        let model = red_at(&picture).expect("the nose is drawn");
        let off = model.normalized().dot(axes.normalized()).clamp(-1.0, 1.0).acos();
        assert!(off < NEAR, "turn {k}: the model's nose at {model:?}, the axes' at {axes:?}");
        told += 1;
    }
    assert!(told >= 12, "{told} turns compared");
}

#[test]
fn a_name_shows_the_apps_model_and_every_other_the_built_in_one() {
    let mut shown = Shown::new();
    let at = turn(turn_at(TUMBLE / 5));
    let built_in = shown.one("drone", at);
    assert!(built_in.pixels().any(|p| *p != built_in[(0, 0)]), "something is drawn");
    shown.set("drone", Some(dumbbell())).expect("a model");
    let own = shown.one("drone", at);
    assert_ne!(own, built_in, "the app's own");
    assert_eq!(shown.one("other", at), built_in, "nobody gave this one a model");
    shown.set("drone", None).expect("taken back");
    assert_eq!(shown.one("drone", at), built_in, "the built-in one again");
}

#[test]
fn two_tracks_of_one_label_show_two_models() {
    let mut shown = Shown::new();
    let at = turn(turn_at(TUMBLE / 5));
    let (first, second) = (TrackId(1), TrackId(2));
    let built_in = shown.of_track(first, "drone", at);
    let slab = Model::new(Scene {
        meshes: vec![cuboid(Vec3::ZERO, Vec3::new(1.0, 0.5, 0.1), RED)],
        lines: Vec::new(),
    });
    shown.set_track(first, Some(dumbbell())).expect("a model");
    shown.set_track(second, Some(slab.clone())).expect("a model");
    let (one, two) = (shown.of_track(first, "drone", at), shown.of_track(second, "drone", at));
    assert_ne!(one, two, "each its own");
    assert!(one != built_in && two != built_in);
    assert_eq!(shown.of_track(TrackId(3), "drone", at), built_in, "a third of the label has none");
    shown.set("drone", Some(slab)).expect("a model");
    assert_eq!(shown.of_track(TrackId(3), "drone", at), two, "the label's");
    assert_eq!(shown.of_track(first, "drone", at), one, "its own goes before the label's");
    shown.set_track(first, None).expect("taken back");
    assert_eq!(shown.of_track(first, "drone", at), two, "the label's again");
}

#[test]
fn a_model_that_cannot_be_drawn_is_refused_and_the_old_one_stays() {
    let mut shown = Shown::new();
    let at = turn(turn_at(TUMBLE / 5));
    shown.set("drone", Some(dumbbell())).expect("a model");
    let own = shown.one("drone", at);
    assert_eq!(shown.set("drone", Some(Model::new(Scene::default()))), Err(ModelRefused::Empty));
    let broken = |change: fn(&mut Mesh)| {
        let mut mesh = cuboid(Vec3::ZERO, Vec3::ONE, RED);
        change(&mut mesh);
        Some(Model::new(Scene { meshes: vec![mesh], lines: Vec::new() }))
    };
    let past = shown.set("drone", broken(|m| m.triangles[0] = [0, 1, 99]));
    assert!(matches!(past, Err(ModelRefused::Mesh(0, _))), "{past:?}");
    let endless = shown.set("drone", broken(|m| m.positions[3].x = f32::NAN));
    assert!(endless.is_err(), "a point nowhere");
    assert_eq!(shown.one("drone", at), own, "what it showed before");
}

#[test]
fn turns_upload_no_triangles_and_a_frame_at_rest_draws_nothing() {
    let mut shown = Shown::new();
    shown.one("drone", turn(turn_at(0)));
    let first = shown.stats();
    assert_eq!(first.uploads, 1, "the triangles once");
    for k in 1..20 {
        shown.one("drone", turn(turn_at(k * TUMBLE / 20)));
    }
    let turned = shown.stats();
    assert_eq!((turned.uploads, turned.scene_bytes), (first.uploads, first.scene_bytes), "only turns changed");
    assert_eq!(turned.passes, first.passes + 19, "a pass a frame");
    for _ in 0..20 {
        shown.harness.step();
    }
    let rest = shown.stats();
    assert_eq!(
        (rest.passes, rest.draws, rest.part_bytes),
        (turned.passes, turned.draws, turned.part_bytes),
        "at rest"
    );
}

#[test]
fn a_kept_picture_allocates_its_shape_alone() {
    let mut shown = Shown::new();
    let at = turn(turn_at(TUMBLE / 5));
    shown.one("drone", at);
    let mut lanes = shown.lanes.borrow_mut();
    let models = lanes.as_mut().and_then(SurfaceProvider::models).expect("models");
    let before = crate::allocations();
    let shape = models.model(&ModelAsk { track: TrackId(1), name: "drone", turn: at, rect: SQUARE });
    models.draw();
    let made = crate::allocations() - before;
    assert!(shape.is_some(), "kept");
    // egui's textured shape holds its texture behind a pointer
    assert!(made <= 1, "{made} allocations");
}

#[test]
fn the_kept_pictures_stay_under_their_bound() {
    let mut shown = Shown::new();
    let large = Rect::from_min_size(pos2(0.0, 0.0), vec2(500.0, 500.0));
    let all = |from: i64| (from..from + 80).map(|k| ("drone".to_owned(), turn(turn_at(k * TUMBLE / 1000)), large)).collect();
    // more large pictures than fit at once, then others, frame after frame
    for frame in 0..4 {
        *shown.asked.borrow_mut() = all(frame * 80);
        shown.harness.step();
        assert_eq!(shown.bytes(), MODEL_BYTES_MAX, "frame {frame}: full, and not above");
    }
    shown.asked.borrow_mut().clear();
    for _ in 0..200 {
        shown.harness.step();
    }
    assert_eq!(shown.bytes(), MODEL_BYTES_MAX, "kept for a while: no model is asked for");
}

#[test]
fn a_lost_graphics_device_draws_on_and_new_lanes_show_the_same_models() {
    let model = dumbbell();
    let at = turn(turn_at(TUMBLE / 5));
    let mut shown = Shown::new();
    shown.set("drone", Some(model.clone())).expect("a model");
    let before = shown.one("drone", at);
    shown.render_state.device.destroy();
    for k in 0..5 {
        *shown.asked.borrow_mut() = vec![("drone".to_owned(), turn(turn_at(k * TUMBLE / 7)), SQUARE)];
        shown.harness.step();
    }

    let mut again = Shown::new();
    again.set("drone", Some(model)).expect("the same model");
    assert_eq!(again.one("drone", at), before, "the same picture on the new device");
    assert_eq!(again.stats().uploads, 1, "its triangles went up once more");
}

struct State {
    sample: SampleStore,
    timeline: Option<Timeline>,
    lanes: Option<GpuLanes>,
    view: ViewState,
    layout: LayoutOwned,
    theme: Theme,
}

/// The tumble's struct and its series of numbers as icon lanes in a timeline drawn by [GpuLanes].
fn timeline(theme: &Theme) -> (Harness<'static, State>, AttitudeTracks) {
    let sample = SampleStore::new(2).expect("sample store");
    let tracks = write_attitude(&sample.store).expect("the tumble");
    let clock = eventfull_samples::ns_clock().expect("clock");
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(10.0)).expect("window");
    let mut layout = LayoutOwned::new("models");
    for t in sample.tracks.into_iter().chain(tracks.angles) {
        layout.lane_mut(t).hidden = true;
    }
    let convention = {
        let [w, x, y, z] = [3, 0, 1, 2].map(SourceOwned::channel);
        TrackOrientationsOwned::one(OrientationOwned::of(FormOwned::Quaternion { w, x, y, z }))
    };
    sample
        .store
        .edit_paths(vec![convention.put(tracks.quaternion, None).expect("an edit")])
        .expect("kept");
    for t in [tracks.quaternion, tracks.items] {
        layout.lane_mut(t).form = LaneForm::Icons;
    }
    let state = State {
        sample,
        timeline: None,
        lanes: None,
        view: ViewState::new(clock, window).expect("view"),
        layout,
        theme: *theme,
    };
    let (builder, render_state) = gpu_harness();
    let h = builder.with_size(vec2(SIZE[0], SIZE[1])).with_step_dt(1.0 / 60.0).build_ui_state(
        move |ui, s: &mut State| {
            if !theme::install_fonts(ui.ctx()) {
                return;
            }
            let lanes = s
                .lanes
                .get_or_insert_with(|| GpuLanes::new(ui.ctx(), Some(&render_state)).expect("a wgpu render state"));
            let timeline = s
                .timeline
                .get_or_insert_with(|| Timeline::new(std::sync::Arc::clone(&s.sample.store), ui.ctx(), &s.view));
            let rect = Rect::from_min_size(ui.min_rect().min, vec2(SIZE[0], SIZE[1]));
            let frame = Frame {
                title: "models",
                clock_name: "host · 1 ns",
                markers: &[],
                run: TickSpan::new(Tick(0), Tick(TUMBLE)),
                narrow_ruler: NarrowRuler::AsSet,
            };
            timeline.show(ui, rect, &s.theme, &mut s.view, &mut s.layout, &frame, Some(lanes)).expect("a frame");
        },
        state,
    );
    (h, tracks)
}

fn model_stats(h: &Harness<'_, State>) -> ModelStats {
    h.state().lanes.as_ref().expect("lanes").model_stats()
}

/// Steps until the timeline settled, and a few frames more.
fn settle(h: &mut Harness<'_, State>) {
    for _ in 0..100 {
        h.step();
        if h.state().timeline.as_ref().is_some_and(Timeline::settled) {
            for _ in 0..30 {
                h.step();
            }
            return;
        }
    }
    panic!("not settled after 100 frames");
}

/// Rests the pointer at `share` of the lane of `track` until its card is up and drawn.
fn hover(h: &mut Harness<'_, State>, track: TrackId, share: f32) {
    let r = h.state().timeline.as_ref().and_then(|t| t.lane_rect(track)).expect("a lane on screen");
    h.hover_at(pos2(r.left() + r.width() * share, r.center().y));
    for _ in 0..100 {
        h.step();
        if h.state().timeline.as_ref().is_some_and(|t| t.hover_popup().is_some()) {
            h.step();
            return;
        }
    }
    panic!("no card after 100 frames");
}

#[test]
fn many_lanes_and_the_card_go_in_one_pass_and_draw_once() {
    let (mut h, tracks) = timeline(&Theme::LIGHT);
    settle(&mut h);
    let lanes = model_stats(&h);
    assert_eq!(lanes.uploads, 1, "one model for both lanes");
    hover(&mut h, tracks.items, 0.5);
    for _ in 0..30 {
        h.step();
    }
    let still = model_stats(&h);
    for _ in 0..10 {
        h.step();
    }
    let later = model_stats(&h);
    assert_eq!((later.passes, later.uploads), (still.passes, 1), "a card at rest draws nothing");
    // all but the first frame's icons are kept: a pan draws those that come into sight, in one pass for both lanes
    h.state_mut()
        .view
        .pan_px(300.0, Viewport::new(f64::from(SIZE[0])).expect("a length"))
        .expect("panned");
    let r = h.state().timeline.as_ref().and_then(|t| t.lane_rect(tracks.items)).expect("a lane");
    h.hover_at(pos2(r.right() + 400.0, 0.0));
    let before = model_stats(&h);
    h.step();
    let after = model_stats(&h);
    assert!(after.passes - before.passes <= 1, "{} passes for two lanes", after.passes - before.passes);
}

/// The two lanes in `theme` with the card over the series.
fn snapshot(theme: &Theme, name: &str) {
    let (mut h, tracks) = timeline(theme);
    settle(&mut h);
    hover(&mut h, tracks.quaternion, 0.4);
    for _ in 0..30 {
        h.step();
    }
    h.snapshot(name);
}

#[test]
fn the_lanes_and_the_card_show_the_model_in_the_light_theme() {
    snapshot(&Theme::LIGHT, "models_light");
}

#[test]
fn the_lanes_and_the_card_show_the_model_in_the_dark_theme() {
    snapshot(&Theme::DARK, "models_dark");
}
