//! Clips of edit tracks in the widget (TL-163): a host places a linked clip of a camera on a picture and a sound
//! track; the picture track draws its frames, the sound track the camera's level as a waveform, both cut to the clip;
//! a drag moves both halves, Delete removes both, and each step is undone by the actor's undo key. The blade cuts a
//! linked pair at a click, Delete lifts one piece and Shift+Delete ripple-deletes another, every later clip of both
//! tracks moving back by its length, each undone in one step (TL-164, TL-165).

use std::sync::Arc;

use egui::{Key, Modifiers, PointerButton, Pos2, Rect, Vec2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use eventfull_core::{Actor, ActorId, AnchorOwned, ClipOwned, ClipSource, EntryRef, OnOwned, Place, Tick, TickSpan, TrackId};
use eventfull_sample_decoders::video::SampleVideo;
use eventfull_samples::store::{MEDIA_CLOCK, MEDIA_FRAMES, SampleStore};
use eventfull_time::{AxisAnchor, SampleRate};
use eventfull_timeline::surface::Body;
use eventfull_timeline::theme::Theme;
use eventfull_timeline::widget::{Frame, Timeline, TimelineOptions};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::clips::clips_on;
use eventfull_view::edit::Editor;
use eventfull_view::{LayoutOwned, ViewState, Window};
use exact_units::Magnitude;

use crate::cpu_harness;

const SIZE: [f32; 2] = [1200.0, 700.0];
const HOST: Actor = Actor { id: ActorId(21), session: 1 };
/// The window on the host clock: 0.2 s from 0.1 s.
const WINDOW: (f64, f64) = (0.1, 0.3);
/// The clip on the edit tracks, host ns: 0.15 s to 0.25 s.
const AT_NS: (i64, i64) = (150_000_000, 250_000_000);
/// What it plays of the camera, media ns: 40 ms to 140 ms.
const PLAYS_NS: (i64, i64) = (40_000_000, 140_000_000);

struct State {
    sample: SampleStore,
    timeline: Option<Timeline>,
    view: ViewState,
    layout: LayoutOwned,
}

fn harness() -> Harness<'static, State> {
    let sample = SampleStore::with_clips(3).expect("sample store");
    let clock = eventfull_samples::ns_clock().expect("clock");
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), WINDOW.0, WINDOW.1).expect("window");
    let state = State {
        sample,
        timeline: None,
        view: ViewState::new(clock, window).expect("view"),
        layout: LayoutOwned::new("clips"),
    };
    let theme = Theme::of(eventfull_timeline::theme::Mode::Light);
    let mut h = cpu_harness().with_size(vec2(SIZE[0], SIZE[1])).with_step_dt(1.0 / 60.0).build_ui_state(
        move |ui, s: &mut State| {
            if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
                return;
            }
            let timeline = s.timeline.get_or_insert_with(|| {
                let mut t = Timeline::with_options(Arc::clone(&s.sample.store), ui.ctx(), &s.view, TimelineOptions::default());
                t.set_editor(Some(Editor::new(HOST, s.view.clock().key())));
                t
            });
            let rect = Rect::from_min_size(ui.min_rect().min, vec2(SIZE[0], SIZE[1]));
            let frame = Frame {
                title: "clips",
                clock_name: "host · 1 ns",
                markers: &[],
                run: TickSpan::new(Tick(0), Tick(400_000_000)),
                narrow_ruler: NarrowRuler::AsSet,
            };
            timeline.show(ui, rect, &theme, &mut s.view, &mut s.layout, &frame, None).expect("a frame");
        },
        state,
    );
    settle(&mut h);
    h
}

fn settle(h: &mut Harness<'_, State>) {
    for _ in 0..12 {
        h.step();
        if h.state_mut().timeline.as_mut().is_some_and(|t| t.settled()) {
            h.step();
            return;
        }
    }
    panic!("the timeline did not settle");
}

fn timeline<'h>(h: &'h Harness<'_, State>) -> &'h Timeline {
    h.state().timeline.as_ref().expect("shown")
}

/// The edit tracks: picture, then sound.
fn edit(h: &Harness<'_, State>) -> [TrackId; 2] {
    h.state().sample.edit.expect("edit tracks")
}

/// The camera's frames, 25 a second on its media clock, 160 × 90.
fn video() -> Arc<SampleVideo> {
    let clock = eventfull_samples::store::media_clock().expect("the media clock");
    let rate = SampleRate::new(Magnitude::ratio(25, 1));
    Arc::new(SampleVideo::new(&clock, Tick(0), rate, MEDIA_FRAMES.cast_unsigned(), [160, 90]).expect("an exact period"))
}

/// The host places the camera's frames and level, [PLAYS_NS] of them, at [AT_NS] on both edit tracks.
fn place(h: &mut Harness<'_, State>) -> EntryRef {
    place_at(h, AT_NS, "take 1")
}

/// The host places the camera's frames and level, [PLAYS_NS] of them, at `at_ns` on both edit tracks, named `name`.
fn place_at(h: &mut Harness<'_, State>, at_ns: (i64, i64), name: &str) -> EntryRef {
    let [v1, a1] = edit(h);
    let [frames, level] = h.state().sample.media.expect("the camera");
    let span = TickSpan::new(Tick(at_ns.0), Tick(at_ns.1)).expect("a span");
    let range = TickSpan::new(Tick(PLAYS_NS.0), Tick(PLAYS_NS.1)).expect("a range");
    let host = h.state().view.clock().key();
    let on = |track| AnchorOwned { clock: host, place: Place::Span(span), on: OnOwned::Track(track) };
    let source = |anchor, track| ClipSource { anchor, track, clock: MEDIA_CLOCK, range };
    let clip = ClipOwned {
        name: name.into(),
        colour: None,
        sources: vec![source(0, frames), source(1, level)],
        effects: Vec::new(),
    };
    let store = Arc::clone(&h.state().sample.store);
    let t = h.state_mut().timeline.as_mut().expect("shown");
    t.set_frames(frames, Some(video()));
    let id = t.editor_mut().expect("editing").place_clip(&store, vec![on(v1), on(a1)], clip).expect("placed");
    settle(h);
    id
}

/// Where the first clip lies on `track`'s lane on screen, from the clips the editor read.
fn clip_rect(h: &Harness<'_, State>, track: TrackId) -> Option<Rect> {
    clip_rect_at(h, track, 0)
}

/// Where clip `n` in time order lies on `track`'s lane on screen, from the clips the editor read.
fn clip_rect_at(h: &Harness<'_, State>, track: TrackId, n: usize) -> Option<Rect> {
    let t = timeline(h);
    let on = clips_on(t.editor().expect("editing").items(), track, h.state().view.clock().key());
    let span = on.get(n)?.span;
    let lane = t.lane_rect(track)?;
    let w = h.state().view.window();
    let x = |tick: Tick| lane.left() + ((tick.0 as f64 * 1e-9 - w.start_s()) / w.span_s()) as f32 * lane.width();
    Some(Rect::from_x_y_ranges(x(span.start())..=x(span.end()), lane.y_range()))
}

/// The clip's spans on the picture and the sound track, host ns.
fn spans(h: &Harness<'_, State>) -> [Vec<(i64, i64)>; 2] {
    let clock = h.state().view.clock().key();
    let items = timeline(h).editor().expect("editing").items();
    edit(h).map(|t| clips_on(items, t, clock).iter().map(|c| (c.span.start().0, c.span.end().0)).collect())
}

fn drag(h: &mut Harness<'_, State>, at: Pos2, by: Vec2) {
    let press = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    h.event(egui::Event::PointerMoved(at));
    h.event(press(at, true));
    h.step();
    h.event(egui::Event::PointerMoved(at + by * 0.5));
    h.step();
    h.event(egui::Event::PointerMoved(at + by));
    h.step();
    h.event(press(at + by, false));
    h.step();
}

fn key(h: &mut Harness<'_, State>, modifiers: Modifiers, k: Key) {
    h.key_press_modifiers(modifiers, k);
    settle(h);
}

/// The picture half shows the camera's frames from 40 ms, cut to the clip; the sound half the level's envelope over
/// the clip, 100 samples of 1 ms; both carry the clip's name for a screen reader.
#[test]
fn a_linked_clip_draws_its_pictures_and_its_waveform() {
    let mut h = harness();
    let [v1, a1] = edit(&h);
    let id = place(&mut h);
    let t = timeline(&h);
    let pictures = t.clip_bodies(v1);
    let Some((item, Some(Ok(Body::Pictures(lane))))) = pictures.first() else {
        panic!("the picture half shows frames: {pictures:?}")
    };
    assert_eq!(*item, id);
    let rect = clip_rect(&h, v1).expect("on screen");
    let lane_rect = t.lane_rect(v1).expect("on screen");
    // a tile stands for a power of two of frames, on multiples of it, so a pan never changes one
    let start = f64::from(rect.left() - lane_rect.left());
    let tiles: Vec<_> = lane.tiles.iter().map(|t| (t.ordinal, t.frames, t.along0, t.along1)).collect();
    let under = lane
        .tiles
        .iter()
        .find(|t| t.along0 <= start + 0.01 && start < t.along1)
        .expect("a tile at the clip's start");
    assert!(
        under.ordinal <= 1 && 1 < under.ordinal + under.frames,
        "40 ms of the camera, its frame 1, at the clip's start: {tiles:?} at {start}"
    );
    let sound = t.clip_bodies(a1);
    let Some((_, Some(Ok(Body::Series(wave))))) = sound.first() else {
        panic!("the sound half shows a waveform: {sound:?}")
    };
    let sound_rect = clip_rect(&h, a1).expect("on screen");
    let left = sound_rect.left() - t.lane_rect(a1).expect("lane").left();
    let right = sound_rect.right() - t.lane_rect(a1).expect("lane").left();
    let alongs: Vec<f64> = wave.points.iter().map(|p| p.along).chain(wave.columns.iter().map(|c| c.along)).collect();
    assert!(!alongs.is_empty(), "the level's envelope");
    // a line runs on to the sample past the clip's end, at most a sample later; the surface's clip cuts it there
    let sample_px = f64::from(sound_rect.width()) / 100.0;
    assert!(
        alongs.iter().all(|a| *a >= f64::from(left) - 0.01 && *a <= f64::from(right) + sample_px + 0.01),
        "only over the clip, {left}..{right}: {:?}",
        alongs.iter().fold((f64::MAX, f64::MIN), |(lo, hi), a| (lo.min(*a), hi.max(*a)))
    );
    assert_eq!(h.query_all_by_label("clip take 1").count(), 2, "one per track the clip lies on");
}

/// A drag of the picture half moves both halves; Delete removes both; Ctrl+Z undoes each step.
#[test]
fn a_drag_moves_both_halves_and_delete_removes_both() {
    let mut h = harness();
    let [v1, _] = edit(&h);
    place(&mut h);
    let before = spans(&h);
    let rect = clip_rect(&h, v1).expect("on screen");
    // 120 points of the 1200-point-wide window of 0.2 s are 20 ms, about
    drag(&mut h, rect.center(), vec2(120.0, 0.0));
    settle(&mut h);
    let moved = spans(&h);
    let shift = moved[0][0].0 - before[0][0].0;
    assert!(shift > 10_000_000, "moved later: {moved:?}");
    assert_eq!(moved[1][0].0 - before[1][0].0, shift, "the sound half moved as far");
    key(&mut h, Modifiers::NONE, Key::Delete);
    assert_eq!(spans(&h), [vec![], vec![]], "both halves removed");
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(spans(&h), moved, "the remove undone");
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(spans(&h), before, "the move undone");
}

fn click(h: &mut Harness<'_, State>, at: Pos2) {
    let press = |pressed| egui::Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    h.event(egui::Event::PointerMoved(at));
    h.step();
    h.event(press(true));
    h.event(press(false));
    h.step();
    settle(h);
}

/// B picks the blade and a click cuts the linked pair at the click on both tracks; Escape drops it. Delete lifts the
/// first piece and leaves its gap; Shift+Delete on the second closes its gap, the later clip moving back on both
/// tracks by the piece's length. Ctrl+Z undoes each step in one.
#[test]
fn a_blade_cuts_a_pair_and_a_ripple_closes_the_gap_on_both_tracks() {
    let mut h = harness();
    let [v1, a1] = edit(&h);
    place(&mut h);
    place_at(&mut h, (270_000_000, 290_000_000), "take 2");
    let placed = spans(&h);
    assert_eq!(placed[0], placed[1], "linked: the same spans on both tracks");

    key(&mut h, Modifiers::NONE, Key::B);
    assert!(timeline(&h).editor().expect("editing").blading(), "B picks the blade");
    let rect = clip_rect(&h, v1).expect("on screen");
    click(&mut h, rect.center());
    let cut = spans(&h);
    assert_eq!(cut[0].len(), 3, "the first clip cut in two: {cut:?}");
    assert_eq!(cut[0], cut[1], "both tracks cut at the same tick");
    let at = cut[0][0].1;
    assert!((at - 200_000_000).abs() < 1_000_000, "cut where clicked, about 0.2 s: {at}");
    assert_eq!(cut[0][1].0, at, "the pieces touch");
    key(&mut h, Modifiers::NONE, Key::Escape);
    assert!(!timeline(&h).editor().expect("editing").blading(), "Escape drops the blade");

    let first = clip_rect_at(&h, a1, 0).expect("on screen").center();
    click(&mut h, first);
    key(&mut h, Modifiers::NONE, Key::Delete);
    let lifted = spans(&h);
    assert_eq!(lifted[0], vec![cut[0][1], cut[0][2]], "a lift leaves its gap");
    assert_eq!(lifted[1], lifted[0], "on both tracks");

    let second = clip_rect_at(&h, v1, 0).expect("on screen").center();
    click(&mut h, second);
    key(&mut h, Modifiers::SHIFT, Key::Delete);
    let rippled = spans(&h);
    let piece = cut[0][1].1 - cut[0][1].0;
    let later = cut[0][2];
    assert_eq!(
        rippled[0],
        vec![(later.0 - piece, later.1 - piece)],
        "the later clip moved back by the piece's length"
    );
    assert_eq!(rippled[1], rippled[0], "on both tracks");

    for (step, want) in [("ripple", &lifted), ("lift", &cut), ("blade", &placed)] {
        key(&mut h, Modifiers::COMMAND, Key::Z);
        assert_eq!(&spans(&h), want, "{step} undone in one step");
    }
}
