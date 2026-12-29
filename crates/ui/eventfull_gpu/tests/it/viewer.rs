//! The frame view as a widget (TL-168, IX-24), as a person uses it: the wheel zooms the picture about the pointer, a
//! drag pans it, a double-click fits it, and the view command shows it fullscreen and back. The picture's left half is
//! red and its right half blue; the colours are read back.

use std::sync::{Arc, Mutex};

use egui::{Event, Modifiers, MouseWheelUnit, PointerButton, Pos2, Rect, TouchPhase, Ui, ViewportCommand, ViewportId, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;
use eventfull_gpu::GpuPictures;
use eventfull_gpu::pictures::{EXIT_FULLSCREEN_LABEL, show_frame_view};
use eventfull_picture::{FixedRate, FrameIndex, Picture, PixelFormat, Plane, YuvColour};
use eventfull_time::{AxisAnchor, ClockKey, FloatSecs, Period, SampleRate, SeriesTiming, Tick};
use eventfull_timeline::input::set_input_map;
use eventfull_timeline::theme::Theme;
use eventfull_view::frames::{FrameSource, FrameView, PictureSize};
use eventfull_view::{Command, CommandEnv, CommandHistory, InputMap, LayoutOwned, ViewState, WheelPreset, Window, apply};
use exact_units::Magnitude;

use crate::gpu_harness;

const SIZE: [f32; 2] = [400.0, 300.0];
/// Where the viewer sits in the host's window: not all of it.
const VIEW: [f32; 2] = [300.0, 200.0];
const RED: [u8; 3] = [255, 0, 0];
const BLUE: [u8; 3] = [0, 0, 255];

/// One frame of a 64 × 32 picture: red left, blue right.
struct Halves {
    index: FixedRate,
    picture: Arc<Picture>,
}

impl Halves {
    fn new() -> Self {
        let clock = eventfull_samples::ns_clock().expect("the clock");
        let row: Vec<u8> = RED.repeat(32).into_iter().chain(BLUE.repeat(32)).collect();
        let plane = Plane { data: row.repeat(32), stride: 64 * 3 };
        let period = Period::of_rate(&clock, SampleRate::new(Magnitude::ratio(1, 1))).expect("an exact period");
        Self {
            index: FixedRate {
                timing: SeriesTiming { start: Tick(0), period },
                len: 1,
                keyframe_every: 1,
            },
            picture: Arc::new(Picture::new(64, 32, PixelFormat::Rgb, YuvColour::default(), vec![plane]).expect("valid")),
        }
    }
}

impl FrameSource for Halves {
    fn clock(&self) -> ClockKey {
        eventfull_samples::ns_clock().expect("the clock").key()
    }

    fn index(&self) -> &dyn FrameIndex {
        &self.index
    }

    fn size(&self) -> [u32; 2] {
        [64, 32]
    }

    fn picture(&self, _ordinal: u64, _size: PictureSize) -> Option<Arc<Picture>> {
        Some(Arc::clone(&self.picture))
    }
}

struct State {
    frames: FrameView,
    view: ViewState,
    layout: LayoutOwned,
    history: CommandHistory,
}

/// No tracks: the commands used here ask nothing of the data.
struct NoData;

impl CommandEnv for NoData {
    fn extent(&self) -> Option<eventfull_time::TickSpan> {
        None
    }
    fn span_of(&self, _: &eventfull_core::ItemRef) -> Option<eventfull_time::TickSpan> {
        None
    }
    fn step(
        &self,
        _: Tick,
        _: eventfull_view::Direction,
        _: Option<&eventfull_core::ItemRef>,
    ) -> Option<(eventfull_core::ItemRef, eventfull_time::TickSpan)> {
        None
    }
    fn step_error(
        &self,
        _: Tick,
        _: eventfull_view::Direction,
        _: Option<&eventfull_core::ItemRef>,
    ) -> Option<(eventfull_core::ItemRef, eventfull_time::TickSpan)> {
        None
    }
    fn tracks(&self) -> &[eventfull_view::lanes::TrackInfo] {
        &[]
    }
}

/// A host's window with the viewer in its upper left (inside the panel's margin), and the window commands it asked for so far.
fn harness(preset: WheelPreset) -> (Harness<'static, State>, Arc<Mutex<Vec<ViewportCommand>>>) {
    let clock = eventfull_samples::ns_clock().expect("the clock");
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(1.0)).expect("a window");
    let mut view = ViewState::new(clock, window).expect("a view");
    view.set_cursor(Some(Tick(0)));
    let state = State {
        frames: FrameView::new(),
        view,
        layout: LayoutOwned::new("viewer"),
        history: CommandHistory::new(),
    };
    let (builder, render_state) = gpu_harness();
    let source = Halves::new();
    let theme = Theme::DARK;
    let mut own: Option<GpuPictures> = None;
    let mut h = builder.with_size(vec2(SIZE[0], SIZE[1])).with_step_dt(1.0 / 60.0).build_ui_state(
        move |ui: &mut Ui, s: &mut State| {
            if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
                return;
            }
            let pictures = own.get_or_insert_with(|| GpuPictures::new(ui.ctx(), Some(&render_state)).expect("a wgpu render state"));
            s.frames.update(&source, s.view.cursor());
            let rect = Rect::from_min_size(ui.min_rect().min, vec2(VIEW[0], VIEW[1]));
            ui.allocate_rect(rect, egui::Sense::hover());
            show_frame_view(ui, rect, &theme, pictures, &mut s.frames, &mut s.view);
        },
        state,
    );
    set_input_map(&h.ctx, InputMap::preset(preset));
    let sent = Arc::new(Mutex::new(Vec::new()));
    for _ in 0..4 {
        step(&mut h, &sent);
    }
    (h, sent)
}

/// One frame, keeping the window commands it sent.
fn step(h: &mut Harness<'_, State>, sent: &Mutex<Vec<ViewportCommand>>) {
    h.step();
    if let Some(v) = h.output().viewport_output.get(&ViewportId::ROOT) {
        sent.lock()
            .expect("one thread")
            .extend(v.commands.iter().filter(|c| matches!(c, ViewportCommand::Fullscreen(_))).cloned());
    }
}

fn settle(h: &mut Harness<'_, State>) {
    for _ in 0..40 {
        h.step();
    }
}

fn pixel(h: &mut Harness<'_, State>, at: Pos2) -> [u8; 3] {
    let img = h.render().expect("render with wgpu");
    let p = img.get_pixel(at.x as u32, at.y as u32).0;
    [p[0], p[1], p[2]]
}

fn close(px: [u8; 3], want: [u8; 3]) -> bool {
    px.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 3)
}

fn wheel(h: &mut Harness<'_, State>, at: Pos2, y: f32, modifiers: Modifiers) {
    h.event(Event::PointerMoved(at));
    h.event(Event::ModifiersChanged(modifiers));
    h.event(Event::MouseWheel {
        source: egui::MouseWheelSource::Unknown,
        unit: MouseWheelUnit::Point,
        delta: vec2(0.0, y),
        phase: TouchPhase::Move,
        modifiers,
    });
    settle(h);
    h.event(Event::ModifiersChanged(Modifiers::NONE));
    h.step();
}

fn button(h: &mut Harness<'_, State>, at: Pos2, pressed: bool) {
    h.event(Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    });
    h.step();
}

fn drag(h: &mut Harness<'_, State>, from: Pos2, to: Pos2) {
    h.event(Event::PointerMoved(from));
    button(h, from, true);
    for k in 1..=4 {
        h.event(Event::PointerMoved(from + (to - from) * (k as f32 / 4.0)));
        h.step();
    }
    button(h, to, false);
}

fn zoom(h: &Harness<'_, State>) -> f64 {
    h.state().frames.zoom().zoom()
}

#[test]
fn the_wheel_zooms_about_the_pointer_a_drag_pans_and_a_double_click_fits() {
    let (mut h, _) = harness(WheelPreset::Eventfull);
    // just right of the middle: blue while fitted
    let probe = pos2(160.0, 100.0);
    assert!(close(pixel(&mut h, probe), BLUE), "{:?}", pixel(&mut h, probe));
    // zoom about a point in the red half: it stays red, and the red grows over the probe
    let at = pos2(120.0, 100.0);
    wheel(&mut h, at, 300.0, Modifiers::NONE);
    assert!(zoom(&h) > 3.0, "the wheel up zooms in: {}", zoom(&h));
    // beside the pointer, which the harness draws over its own point
    assert!(close(pixel(&mut h, at + vec2(0.0, 30.0)), RED), "under the pointer stays red");
    assert!(close(pixel(&mut h, probe), RED), "the red half covers the probe: {:?}", pixel(&mut h, probe));
    // zoomed, the picture covers the letterbox too
    assert!(close(pixel(&mut h, pos2(120.0, 15.0)), RED));
    // dragged left, the blue half comes in
    drag(&mut h, pos2(280.0, 100.0), pos2(20.0, 100.0));
    assert!(close(pixel(&mut h, probe), BLUE), "a drag pans: {:?}", pixel(&mut h, probe));
    let zoomed = zoom(&h);
    assert!(zoomed > 3.0, "and keeps the zoom");
    // a double-click fits
    h.event(Event::PointerMoved(probe));
    for _ in 0..2 {
        button(&mut h, probe, true);
        button(&mut h, probe, false);
    }
    assert!(h.state().frames.zoom().is_fit(), "{}", zoom(&h));
    h.step();
    assert!(close(pixel(&mut h, pos2(120.0, 15.0)), [0, 0, 0]), "the letterbox is back");
}

#[test]
fn the_viewer_zooms_with_each_preset_s_keys_and_hurries_with_its_fast_key() {
    for preset in WheelPreset::ALL {
        let (zoom_key, fast) = match preset {
            WheelPreset::Eventfull => (Modifiers::COMMAND, Modifiers::ALT),
            WheelPreset::Resolve => (Modifiers::ALT, Modifiers::SHIFT),
        };
        let turned = |modifiers| {
            let (mut h, _) = harness(preset);
            wheel(&mut h, pos2(150.0, 100.0), 4.0, modifiers);
            zoom(&h).ln()
        };
        let plain = turned(Modifiers::NONE);
        assert!(plain > 0.0, "{preset:?}: the wheel zooms");
        let hurried = turned(fast);
        assert!((hurried / plain - 5.0).abs() < 0.01, "{preset:?}: {hurried} for {plain}");
        assert!((turned(zoom_key) / plain - 1.0).abs() < 0.01, "{preset:?}: the zoom key zooms as far");
    }
}

#[test]
fn the_command_shows_the_viewer_fullscreen_and_back() {
    let (mut h, sent) = harness(WheelPreset::Eventfull);
    let corner = pos2(390.0, 150.0);
    let outside = pixel(&mut h, corner);
    let toggle = |h: &mut Harness<'_, State>| {
        let s = h.state_mut();
        let cmd = Command::from_id("view.viewer_fullscreen", Vec::new()).expect("listed");
        apply(&cmd, &mut s.view, &mut s.layout, &mut s.history, &NoData).expect("runs");
    };
    wheel(&mut h, pos2(150.0, 100.0), 4.0, Modifiers::NONE);
    let zoomed = zoom(&h);
    toggle(&mut h);
    step(&mut h, &sent);
    step(&mut h, &sent);
    assert_eq!(*sent.lock().expect("one thread"), [ViewportCommand::Fullscreen(true)]);
    assert!(close(pixel(&mut h, corner), BLUE), "the picture fills the window: {:?}", pixel(&mut h, corner));
    assert_eq!(zoom(&h), zoomed, "the zoom stays");
    // the host's key again
    toggle(&mut h);
    step(&mut h, &sent);
    step(&mut h, &sent);
    assert_eq!(sent.lock().expect("one thread").last(), Some(&ViewportCommand::Fullscreen(false)));
    assert_eq!(pixel(&mut h, corner), outside, "back in its place");
    // or the button
    toggle(&mut h);
    step(&mut h, &sent);
    step(&mut h, &sent);
    h.get_by_label(EXIT_FULLSCREEN_LABEL).click();
    step(&mut h, &sent);
    step(&mut h, &sent);
    assert!(!h.state().view.viewer_fullscreen());
    assert_eq!(sent.lock().expect("one thread").len(), 4, "once each way: {:?}", sent.lock().expect("one thread"));
}
