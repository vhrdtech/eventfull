//! Paths too long for one frame on the XY view (TL-374): drawn over several frames with the progress shown, thinned with
//! a word about it where there is no GPU, and played in two linked views, each in a window and a thread of its own.

use std::collections::HashMap;
use std::sync::Arc;

use egui::{Pos2, Rect, Shape};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan};
use eventfull_timeline::phosphor::{BeamFrame, BeamKept, BeamProvider, GlassFrame};
use eventfull_timeline::theme::{Mode, Theme, install_fonts};
use eventfull_timeline::xy::{LIT_SAMPLES_MAX, XyLayer, XyNote, XyView};
use eventfull_view::xy::{Beam, XyLook, XyPath, XyStyle, YAxis};
use eventfull_view::{ManualPlayClock, PlayClock, Speed, ViewContext, ViewState, Window};
use exact_units::Nanos;

use crate::cpu_harness;

const SIZE: [f32; 2] = [640.0, 420.0];
/// The samples of a picture and the ticks between them: 192 kHz.
const PICTURE: i64 = 3200;
const STEP: i64 = 5208;
/// The pictures of the film.
const PICTURES: i64 = 300;

/// A provider that keeps what a GPU would: the segments of each beam since it began, and the most of a frame.
#[derive(Default)]
struct Gpu {
    taken: HashMap<u64, (u64, u64)>,
    most: usize,
    /// It lost all light, as in another window.
    is_lost: bool,
}

impl BeamProvider for Gpu {
    fn kept(&self, beam: &Beam, _: Rect) -> BeamKept {
        let is_whole = self.taken.get(&beam.id()) == Some(&(beam.version(), beam.added()));
        if is_whole && !self.is_lost {
            BeamKept::Whole
        } else {
            BeamKept::Lost
        }
    }

    fn beam(&mut self, frame: &BeamFrame<'_>) -> Option<Shape> {
        let (version, new) = (frame.beam.version(), frame.beam.segments().len());
        let had = self.taken.get(&frame.beam.id()).filter(|t| t.0 == version).map_or(0, |t| t.1);
        assert_eq!(had + new as u64, frame.beam.added(), "every segment once");
        self.taken.insert(frame.beam.id(), (version, frame.beam.added()));
        self.most = self.most.max(new);
        self.is_lost = false;
        None
    }

    fn glass(&mut self, _: &GlassFrame) -> Option<Shape> {
        None
    }
}

/// Circles about a middle that goes round itself, one a picture.
fn film(pictures: i64) -> XyPath {
    let mut p = XyPath::new(false);
    grow(&mut p, pictures);
    p
}

fn grow(p: &mut XyPath, pictures: i64) {
    for i in i64::try_from(p.len()).expect("short")..pictures * PICTURE {
        let (k, a) = (i / PICTURE, (i % PICTURE) as f64 / PICTURE as f64 * core::f64::consts::TAU);
        let to = k as f64 * 0.7;
        p.push(Tick(i * STEP), to.cos() * 2.0 + a.cos(), to.sin() * 2.0 + a.sin(), None).expect("ascending");
    }
}

fn layer(path: XyPath) -> XyLayer {
    XyLayer { name: "film".to_owned(), path: Arc::new(path) }
}

fn view_of(ctx: &ViewContext, look: XyLook) -> XyView {
    let mut xy = XyView::new(ctx, &eventfull_samples::ns_clock().expect("clock"));
    xy.set_look(look);
    xy.set_path(Some(layer(film(PICTURES))));
    xy
}

fn phosphor(persistence: Option<Nanos<u64>>) -> XyLook {
    XyLook { style: XyStyle::Phosphor, persistence, ..XyLook::default() }
}

struct State {
    xy: XyView,
    gpu: Option<Gpu>,
}

fn harness(look: XyLook, gpu: Option<Gpu>) -> Harness<'static, State> {
    let ctx = ViewContext::new(eventfull_samples::ns_clock().expect("clock").key());
    let state = State { xy: view_of(&ctx, look), gpu };
    let theme = Theme::of(Mode::Light);
    cpu_harness().with_size(SIZE).with_step_dt(1.0 / 60.0).build_ui_state(
        move |ui, s: &mut State| {
            if install_fonts(ui.ctx()) {
                let beams = s.gpu.as_mut().map(|g| g as &mut dyn BeamProvider);
                s.xy.show(ui, Rect::from_min_size(Pos2::ZERO, SIZE.into()), (&theme, beams), None);
            }
        },
        state,
    )
}

/// Light kept for ever and a line take a long path over several frames, none longer than the rest, say how far they are
/// until all of it is there, and then rest.
#[test]
fn a_long_path_is_drawn_over_frames_and_says_how_far_it_is() {
    for look in [phosphor(None), XyLook::default()] {
        let mut h = harness(look, Some(Gpu::default()));
        // the harness has drawn frames of its own: from the start again
        h.state_mut().xy.set_path(Some(layer(film(PICTURES))));
        let mut last = 0.0;
        let mut said = 0;
        for _ in 0..200 {
            h.step();
            if let [XyNote::Drawing(done)] = h.state().xy.notes()[..] {
                assert!((last..1.0).contains(&done), "{done} after {last}");
                last = done;
                said += 1;
                assert!(h.query_by_label_contains("Drawing the path: ").is_some(), "the view says so");
            }
            if h.state().xy.cost().unfinished == 0 {
                break;
            }
        }
        assert!(said >= 2, "{said} frames with the progress as {:?}", look.style);
        assert_eq!((h.state().xy.notes(), h.state().xy.cost().unfinished), (vec![], 0));
        assert!(h.query_by_label_contains("Drawing the path").is_none());
        let gpu = h.state().gpu.as_ref().expect("a gpu");
        assert!(gpu.most <= 2 * LIT_SAMPLES_MAX, "{} segments in a frame", gpu.most);
        let (_, added) = gpu.taken.values().max_by_key(|t| t.1).expect("drawn");
        assert!(*added > 200_000, "strokes at full detail: {added}");
        h.step();
        assert_eq!(h.state().xy.cost().lit, 0, "at rest");
    }
}

/// Without a GPU a line is thinned, and the view says so until it is zoomed to where it is whole.
#[test]
fn a_line_thinned_without_a_gpu_says_so() {
    let mut h = harness(XyLook::default(), None);
    h.run_steps(3);
    assert!(
        matches!(h.state().xy.notes()[..], [XyNote::Thinned(step)] if step > 1.0),
        "{:?}",
        h.state().xy.notes()
    );
    assert!(h.query_by_label_contains("Path thinned").is_some());
    let near = h.state().xy.transform().expect("fitted").zoomed_about([0.0, 0.0], 1e4);
    h.state_mut().xy.set_transform(near);
    h.run_steps(2);
    assert_eq!(h.state().xy.notes(), []);
}

/// A light that fades takes only what a frame of a play adds, at any place of the film, and none of it is unfinished.
#[test]
fn a_playing_frame_lights_only_what_is_new() {
    let clock = eventfull_samples::ns_clock().expect("clock");
    let ctx = ViewContext::new(clock.key());
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(6.0)).expect("window");
    let mut timeline = ViewState::new(clock, window).expect("view");
    timeline.link(&ctx).expect("same clock");
    let time = ManualPlayClock::new();
    let play: Arc<dyn PlayClock> = Arc::new(time.clone());
    timeline.set_cursor(Some(Tick(1_000_000_000)));
    timeline.transport_mut().play(Speed::FORWARD);
    let all = TickSpan::new(Tick(0), Tick(PICTURES * PICTURE * STEP)).expect("a span");
    timeline.advance(&play, Some(all)).expect("plays");

    // two views of one play, each drawn in a window of its own by a thread of its own
    let views = [phosphor(Some(Nanos::new(20_000_000))), phosphor(Some(Nanos::new(50_000_000)))].map(|look| view_of(&ctx, look));
    let (tell, told) = std::sync::mpsc::sync_channel(views.len());
    let windows = views.map(|mut xy| {
        let (go, gone) = std::sync::mpsc::sync_channel::<bool>(1);
        let tell = tell.clone();
        let thread = std::thread::spawn(move || {
            let (egui, theme, mut gpu) = (egui::Context::default(), Theme::of(Mode::Dark), Gpu::default());
            for is_moved in gone {
                if is_moved {
                    gpu = Gpu::default();
                }
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, SIZE.into())),
                    ..egui::RawInput::default()
                };
                let mut out = egui.run_ui(input, |ui| {
                    if install_fonts(ui.ctx()) {
                        xy.show(ui, Rect::from_min_size(Pos2::ZERO, SIZE.into()), (&theme, Some(&mut gpu)), None);
                    }
                });
                out.textures_delta.clear();
                let version = xy.beam().map(Beam::version);
                tell.send((xy.cursor(), xy.cost(), version)).expect("the test waits");
            }
        });
        (go, thread)
    });
    drop(tell);
    let frame = |is_moved: bool| {
        for (go, _) in &windows {
            go.send(is_moved).expect("the window lives");
        }
        [(); 2].map(|()| told.recv().expect("a frame"))
    };
    for _ in 0..3 {
        frame(false);
    }
    let versions = frame(false).map(|f| f.2);
    assert_eq!(versions, [Some(1); 2], "lit once");
    for k in 1..=40 {
        time.step(FloatSecs::of(1.0 / 64.0));
        // a view taken to another window half way has no light there: it lights what shows at once
        let is_moved = k == 20;
        for (cursor, cost, version) in frame(is_moved) {
            assert_eq!(cursor, Some(Tick(1_000_000_000 + k * 15_625_000)), "each window at the play's own time");
            assert_eq!(cost.unfinished, 0, "the picture is whole in every frame");
            assert_eq!(version, Some(if k < 20 { 1 } else { 2 }), "frame {k}");
            // 3000 samples a frame of a circle of some 400 points
            let most = if is_moved { 30_000 } else { 3100 };
            assert!((100..=most).contains(&cost.lit), "{} segments in frame {k}", cost.lit);
        }
    }
    for (go, thread) in windows {
        drop(go);
        thread.join().expect("the window closes");
    }
}

/// While the host reads the path, the view says how far, and fits what there is until a person moves it.
#[test]
fn a_path_being_read_says_so_and_stays_fitted() {
    let mut h = harness(phosphor(None), Some(Gpu::default()));
    h.state_mut().xy.set_path(None);
    h.state_mut().xy.set_y_axis(YAxis::Down);
    h.state_mut().xy.set_path(Some(layer(film(1))));
    h.state_mut().xy.set_reading(Some(0.25));
    h.run_steps(2);
    assert!(h.query_by_label("Reading the path: 25 %").is_some());
    let first = h.state().xy.transform().expect("fitted");
    grow(h.state_mut().xy.path_mut().expect("a path"), 10);
    h.run_steps(2);
    let second = h.state().xy.transform().expect("fitted");
    assert!(second.px_per_unit() < first.px_per_unit(), "it grew out of the view: fitted again");
    let moved = second.panned_px([10.0, 0.0]);
    h.state_mut().xy.set_transform(moved);
    grow(h.state_mut().xy.path_mut().expect("a path"), 20);
    h.run_steps(2);
    assert_eq!(h.state().xy.transform(), Some(moved), "a view somebody moved stays");
    h.state_mut().xy.set_reading(None);
    h.run_steps(2);
    assert!(h.query_by_label_contains("Reading the path").is_none());
}
