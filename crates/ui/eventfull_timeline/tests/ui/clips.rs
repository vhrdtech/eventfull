//! Clips of edit tracks in the widget (TL-163): a host places a linked clip of a camera on a picture and a sound
//! track; the picture track draws its frames, the sound track the camera's level as a waveform, both cut to the clip;
//! a drag moves both halves, Delete removes both, and each step is undone by the actor's undo key. The blade cuts a
//! linked pair at a click, Delete lifts one piece and Shift+Delete ripple-deletes another, every later clip of both
//! tracks moving back by its length, each undone in one step (TL-164, TL-165). A clip's edge drags either way, Alt
//! trimming one half, never past what its source holds (TL-166); a copied pair pastes at the playhead and an Alt-drag
//! leaves a copy (TL-167). With a host's clip writer, every one of these edits goes to the writer and the project stays
//! as it was (TL-192).

use std::sync::{Arc, Mutex};

use egui::{Color32, Key, Modifiers, PointerButton, Pos2, Rect, Vec2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use eventfull_core::{Actor, ActorId, AnchorOwned, ClipOwned, ClipSource, EntryRef, OnOwned, Place, Tick, TickSpan, TrackId};
use eventfull_sample_decoders::video::SampleVideo;
use eventfull_samples::store::{MEDIA_CLOCK, MEDIA_FRAMES, SampleStore};
use eventfull_store::Store;
use eventfull_time::{AxisAnchor, FloatSecs, SampleRate};
use eventfull_timeline::surface::Body;
use eventfull_timeline::theme::Theme;
use eventfull_timeline::widget::{EditEvent, Frame, Timeline, TimelineOptions};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::clips::clips_on;
use eventfull_view::colour::LaneColour;
use eventfull_view::comments::Written;
use eventfull_view::edit::{ClipWrite, ClipWriter, EditCommand, EditError, Editor};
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
    /// What each frame's edits did, oldest first.
    edits: Vec<EditEvent>,
    /// The clip edits a host's writer was sent, oldest first; none while the editor makes them.
    sent: Option<Sent>,
}

/// The clip edits a writer took.
type Sent = Arc<Mutex<Vec<ClipWrite>>>;

/// A host's clip writer that keeps every edit it takes, as one sending them to another process does.
struct Sender(Sent);

impl ClipWriter for Sender {
    fn write(&mut self, _store: &Store, write: ClipWrite) -> Result<Option<Written>, EditError> {
        self.0.lock().expect("no test panics holding it").push(write);
        Ok(Some(Written::Sent))
    }
}

fn harness() -> Harness<'static, State> {
    harness_sending(None)
}

/// As [harness], the clips' edits sent to a writer that keeps them in `sent`.
fn harness_sending(sent: Option<Sent>) -> Harness<'static, State> {
    let sample = SampleStore::with_clips(3).expect("sample store");
    let clock = eventfull_samples::ns_clock().expect("clock");
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(WINDOW.0), FloatSecs::of(WINDOW.1)).expect("window");
    let state = State {
        sample,
        timeline: None,
        view: ViewState::new(clock, window).expect("view"),
        layout: LayoutOwned::new("clips"),
        edits: Vec::new(),
        sent,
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
                t.set_clip_writer(s.sent.clone().map(|sent| Box::new(Sender(sent)) as Box<dyn ClipWriter>));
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
            let shown = timeline.show(ui, rect, &theme, &mut s.view, &mut s.layout, &frame, None).expect("a frame");
            s.edits.extend(shown.edit);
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
    place_playing(h, at_ns, PLAYS_NS, name)
}

/// The host places the camera's frames and level, `plays_ns` of them, at `at_ns` on both edit tracks, named `name`.
fn place_playing(h: &mut Harness<'_, State>, at_ns: (i64, i64), plays_ns: (i64, i64), name: &str) -> EntryRef {
    let [v1, a1] = edit(h);
    let [frames, level] = h.state().sample.media.expect("the camera");
    let span = TickSpan::new(Tick(at_ns.0), Tick(at_ns.1)).expect("a span");
    let range = TickSpan::new(Tick(plays_ns.0), Tick(plays_ns.1)).expect("a range");
    let host = h.state().view.clock().key();
    let on = |track| AnchorOwned {
        clock: host,
        place: Place::Span(span),
        on: OnOwned::Track(track),
        run: None,
    };
    let source = |anchor, track| ClipSource { anchor, track, clock: MEDIA_CLOCK, range, run: None };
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
    let x = |tick: Tick| lane.left() + ((tick.0 as f64 * 1e-9 - w.start().get()) / w.span().get()) as f32 * lane.width();
    Some(Rect::from_x_y_ranges(x(span.start())..=x(span.end()), lane.y_range()))
}

/// The clip's spans on the picture and the sound track, host ns.
fn spans(h: &Harness<'_, State>) -> [Vec<(i64, i64)>; 2] {
    let clock = h.state().view.clock().key();
    let items = timeline(h).editor().expect("editing").items();
    edit(h).map(|t| clips_on(items, t, clock).iter().map(|c| (c.span.start().0, c.span.end().0)).collect())
}

fn drag(h: &mut Harness<'_, State>, at: Pos2, by: Vec2) {
    drag_with(h, at, by, Modifiers::NONE);
}

/// Presses the primary button at `at` with `modifiers` held, moves by `by` in two steps, releases it.
fn drag_with(h: &mut Harness<'_, State>, at: Pos2, by: Vec2, modifiers: Modifiers) {
    let press = |pos, pressed| egui::Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers };
    h.event(egui::Event::ModifiersChanged(modifiers));
    h.event(egui::Event::PointerMoved(at));
    h.event(press(at, true));
    h.step();
    h.event(egui::Event::PointerMoved(at + by * 0.5));
    h.step();
    h.event(egui::Event::PointerMoved(at + by));
    h.step();
    h.event(press(at + by, false));
    h.step();
    h.event(egui::Event::ModifiersChanged(Modifiers::NONE));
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

/// The colours of the outlines of the clip that lies at `rect`: its own frame, then the selection's.
fn outlines(h: &Harness<'_, State>, rect: Rect) -> Vec<Color32> {
    let near = |a: Pos2, b: Pos2| (a - b).abs().max_elem() < 3.0;
    let around = |r: Rect| near(r.min, rect.min) && near(r.max, rect.max);
    let shapes = h.output().shapes.iter().filter_map(|s| match &s.shape {
        egui::Shape::Rect(r) if r.stroke.width > 0.0 && around(r.rect) => Some(r.stroke.color),
        _ => None,
    });
    shapes.collect()
}

/// A clip without a colour of its own has its track's, so it looks selected only once it is.
#[test]
fn a_clip_has_its_tracks_colour_and_the_accent_only_when_selected() {
    let mut h = harness();
    place(&mut h);
    let [v1, a1] = edit(&h);
    let theme = Theme::of(eventfull_timeline::theme::Mode::Light);
    let own = LaneColour::Custom { rgb: 0x0060_7080 };
    h.state_mut().layout.lane_mut(v1).colour = Some(own);
    // a clip just placed is selected
    let timeline = h.state_mut().timeline.as_mut().expect("shown");
    timeline.editor_mut().expect("editing").select(None);
    settle(&mut h);
    let rect = clip_rect(&h, v1).expect("on screen");
    let sound = clip_rect(&h, a1).expect("on screen");
    assert_eq!(outlines(&h, rect), [theme.colors.lane(own)], "the track's colour alone");
    let of_sound = outlines(&h, sound);
    assert!(
        of_sound.len() == 1 && !of_sound.contains(&theme.colors.accent),
        "one frame, not the accent: {of_sound:?}"
    );

    click(&mut h, rect.center());
    assert_eq!(outlines(&h, rect), [theme.colors.lane(own), theme.colors.accent], "outlined once selected");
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

/// The level's samples, 1 ms apart from 0, reach one tick past the last one's at 1.599 s of the media clock.
const LEVEL_END_NS: i64 = 1_599_000_001;

/// Points along `track`'s lane for `ms` of the window.
fn px(h: &Harness<'_, State>, track: TrackId, ms: f64) -> f32 {
    let lane = timeline(h).lane_rect(track).expect("on screen");
    (ms * 1e-3 / h.state().view.window().span().get()) as f32 * lane.width()
}

/// What each clip on `track` plays of its source, media ns, in time order.
fn plays(h: &Harness<'_, State>, track: TrackId) -> Vec<(i64, i64)> {
    let clock = h.state().view.clock().key();
    let items = timeline(h).editor().expect("editing").items();
    clips_on(items, track, clock)
        .iter()
        .map(|c| c.sources.first().map_or((0, 0), |s| (s.range.start().0, s.range.end().0)))
        .collect()
}

/// The sound half's end drags later and earlier, the picture following, what it plays growing and shrinking with it;
/// with Alt held only the sound's end moves. A drag past what the level holds is refused and changes nothing. Ctrl+Z
/// undoes each trim in one step.
#[test]
fn an_audio_clip_trims_both_ways_and_not_past_its_source() {
    let mut h = harness();
    let [v1, a1] = edit(&h);
    place(&mut h);
    place_playing(&mut h, (270_000_000, 290_000_000), (LEVEL_END_NS - 20_000_000, LEVEL_END_NS), "end");
    let placed = spans(&h);
    let end = |h: &Harness<'_, State>, track, n| {
        let r = clip_rect_at(h, track, n).expect("on screen");
        egui::pos2(r.right() - 2.0, r.center().y)
    };

    let at = end(&h, a1, 0);
    let by = px(&h, a1, 10.0);
    drag(&mut h, at, vec2(by, 0.0));
    settle(&mut h);
    let longer = spans(&h);
    let grown = longer[1][0].1 - placed[1][0].1;
    assert!((8_000_000..12_000_000).contains(&grown), "about 10 ms later: {longer:?}");
    assert_eq!(longer[0], longer[1], "the picture follows");
    let p = plays(&h, a1)[0];
    assert_eq!(p, (PLAYS_NS.0, PLAYS_NS.1 + grown), "the level plays as much longer");

    let at = end(&h, a1, 0);
    let by = -px(&h, a1, 30.0);
    drag(&mut h, at, vec2(by, 0.0));
    settle(&mut h);
    let shorter = spans(&h);
    assert!(shorter[1][0].1 < placed[1][0].1 - 15_000_000, "earlier than placed: {shorter:?}");
    assert_eq!(shorter[0], shorter[1], "the picture follows");

    let at = end(&h, a1, 0);
    let by = px(&h, a1, 10.0);
    drag_with(&mut h, at, vec2(by, 0.0), Modifiers::ALT);
    settle(&mut h);
    let split = spans(&h);
    assert!(split[1][0].1 > shorter[1][0].1 + 8_000_000, "the sound's end later: {split:?}");
    assert_eq!(split[0], shorter[0], "Alt leaves the picture");
    assert_eq!(h.query_all_by_label("clip take 1").count(), 2, "still one linked clip");

    let at = end(&h, v1, 1);
    let by = px(&h, v1, 5.0);
    h.state_mut().edits.clear();
    drag(&mut h, at, vec2(by, 0.0));
    settle(&mut h);
    assert_eq!(spans(&h), split, "past what the level holds: refused");
    assert!(
        matches!(h.state().edits.as_slice(), [EditEvent::Refused(why)] if why.contains("past what its source holds")),
        "{:?}",
        h.state().edits
    );

    for (step, want) in [("alt trim", &shorter), ("shorter", &longer), ("longer", &placed)] {
        key(&mut h, Modifiers::COMMAND, Key::Z);
        assert_eq!(&spans(&h), want, "{step} undone in one step");
    }
}

/// A click selects the pair and a copy takes it; a click on an empty place of the lane puts the playhead there and a
/// paste puts the pair at it, on both tracks, as a window sends Ctrl+C and Ctrl+V. Ctrl+Z undoes the paste in one step.
#[test]
fn a_copied_pair_pastes_at_the_playhead() {
    let mut h = harness();
    let [v1, a1] = edit(&h);
    place(&mut h);
    let placed = spans(&h);
    let at = clip_rect(&h, a1).expect("on screen").center();
    click(&mut h, at);
    h.event(egui::Event::Copy);
    settle(&mut h);
    let lane = timeline(&h).lane_rect(a1).expect("on screen");
    let empty = egui::pos2(lane.left() + px(&h, a1, 170.0), lane.center().y);
    click(&mut h, empty);
    let playhead = h.state().view.cursor().expect("a click puts the playhead").0;
    assert!((260_000_000..280_000_000).contains(&playhead), "about 0.27 s: {playhead}");
    h.hover_at(egui::pos2(SIZE[0] / 2.0, SIZE[1] - 2.0));
    h.event(egui::Event::Paste("clip take 1".into()));
    settle(&mut h);
    let pasted = spans(&h);
    let len = AT_NS.1 - AT_NS.0;
    let want = vec![(AT_NS.0, AT_NS.1), (playhead, playhead + len)];
    assert_eq!(pasted, [want.clone(), want], "the pair at the playhead on both tracks");
    assert_eq!(plays(&h, v1), vec![PLAYS_NS, PLAYS_NS], "playing what the original plays");
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(spans(&h), placed, "the paste undone in one step");
}

/// An Alt-drag of the picture half moves a copy of the pair and leaves it in place; Ctrl+Z takes the copy away.
#[test]
fn an_alt_drag_leaves_a_copy() {
    let mut h = harness();
    let [v1, _] = edit(&h);
    place_at(&mut h, (150_000_000, 180_000_000), "short");
    let placed = spans(&h);
    let rect = clip_rect(&h, v1).expect("on screen");
    let by = px(&h, v1, 60.0);
    drag_with(&mut h, rect.center(), vec2(by, 0.0), Modifiers::ALT);
    settle(&mut h);
    let copied = spans(&h);
    assert_eq!(copied[0].len(), 2, "the original and its copy: {copied:?}");
    assert_eq!(copied[0][0], placed[0][0], "the original stays");
    let by = copied[0][1].0 - placed[0][0].0;
    assert!((50_000_000..70_000_000).contains(&by), "the copy about 60 ms later: {copied:?}");
    assert_eq!(copied[0], copied[1], "both halves copied");
    assert_eq!(h.query_all_by_label("clip short").count(), 4, "two linked clips");
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(spans(&h), placed, "the copy undone in one step");
}

/// A window with a host's clip writer over one placed clip: the harness, what the writer took, the clip, its spans and
/// the project's version.
struct Sending {
    h: Harness<'static, State>,
    sent: Sent,
    id: EntryRef,
    placed: [Vec<(i64, i64)>; 2],
    version: u64,
}

/// The window of [Sending], its clip placed.
fn sending() -> Sending {
    let sent: Sent = Arc::default();
    let mut h = harness_sending(Some(Arc::clone(&sent)));
    let id = place(&mut h);
    let placed = spans(&h);
    let version = h.state().sample.store.project().version();
    Sending { h, sent, id, placed, version }
}

/// The edits the writer took since the last take.
fn take(sent: &Sent) -> Vec<ClipWrite> {
    core::mem::take(&mut *sent.lock().expect("no test panics holding it"))
}

/// Each of the `n` frame events said sent, and the clips and the project are as they were.
fn sent_only(h: &Harness<'_, State>, n: usize, placed: &[Vec<(i64, i64)>; 2], version: u64) {
    assert!(h.state().edits.iter().all(|e| *e == EditEvent::Sent), "each sent: {:?}", h.state().edits);
    assert_eq!(h.state().edits.len(), n, "one event per edit: {:?}", h.state().edits);
    assert_eq!(&spans(h), placed, "the clips stay where they were");
    assert_eq!(h.state().sample.store.project().version(), version, "the project took no call");
}

/// With a host's clip writer, the blade's cut, Delete, Shift+Delete, Ctrl+D, a cut, a paste and Ctrl+B each go to the
/// writer as one clip edit naming the clip as read, each frame's event says it was sent, and the project stays as it
/// was: the process that writes it makes them (TL-192).
#[test]
fn a_clip_writer_takes_the_blade_and_the_keys_and_the_project_stays() {
    let Sending { mut h, sent, id, placed, version } = sending();
    let [v1, a1] = edit(&h);
    let rect = clip_rect(&h, v1).expect("on screen");

    key(&mut h, Modifiers::NONE, Key::B);
    click(&mut h, rect.center());
    key(&mut h, Modifiers::NONE, Key::Escape);
    let blade = take(&sent);
    let [ClipWrite::Blade { clip, at }] = blade.as_slice() else {
        panic!("one cut: {blade:?}")
    };
    assert_eq!(clip.item.id, id, "the clip clicked, as read");
    assert!((at.0 - 200_000_000).abs() < 1_000_000, "at the click, about 0.2 s: {at:?}");

    click(&mut h, rect.center());
    key(&mut h, Modifiers::NONE, Key::Delete);
    key(&mut h, Modifiers::SHIFT, Key::Delete);
    key(&mut h, Modifiers::COMMAND, Key::D);
    h.event(egui::Event::Cut);
    settle(&mut h);
    let keyed = take(&sent);
    assert!(
        matches!(
            keyed.as_slice(),
            [
                ClipWrite::Lift { clip: a },
                ClipWrite::RippleDelete { clip: b, unlocked },
                ClipWrite::Duplicate { clips },
                ClipWrite::Lift { clip: c },
            ] if [a, b, c].iter().all(|s| s.item.id == id) && unlocked.is_empty() && clips.len() == 1
        ),
        "lift, ripple delete, duplicate, a cut's lift: {keyed:?}"
    );

    let lane = timeline(&h).lane_rect(a1).expect("on screen");
    let empty = egui::pos2(lane.left() + px(&h, a1, 170.0), lane.center().y);
    click(&mut h, empty);
    let playhead = h.state().view.cursor().expect("a click puts the playhead");
    h.hover_at(egui::pos2(SIZE[0] / 2.0, SIZE[1] - 2.0));
    h.event(egui::Event::Paste("clip take 1".into()));
    settle(&mut h);
    h.state_mut().view.set_cursor(Some(Tick(200_000_000)));
    key(&mut h, Modifiers::COMMAND, Key::B);
    let pasted = take(&sent);
    assert!(
        matches!(
            pasted.as_slice(),
            [ClipWrite::Paste { copied, at }, ClipWrite::Split { at: split }]
                if copied.items().len() == 1 && *at == playhead && *split == Tick(200_000_000)
        ),
        "the cut clip pasted at the playhead, a split at it: {pasted:?}"
    );
    sent_only(&h, 7, &placed, version);
}

/// With a host's clip writer, a drag of a clip, a drag of its edge, the same with Alt, an Alt-drag of the clip and
/// Ctrl+Z go to the writer: a move, a linked trim, a trim of one half, a copy pasted where it was dropped, an undo.
#[test]
fn a_clip_writer_takes_the_drags_and_the_undo() {
    let Sending { mut h, sent, placed, version, .. } = sending();
    let [v1, a1] = edit(&h);
    let rect = clip_rect(&h, v1).expect("on screen");
    let end = clip_rect(&h, a1).expect("on screen");
    let end = egui::pos2(end.right() - 2.0, end.center().y);
    let (ten, sixty) = (px(&h, a1, 10.0), px(&h, v1, 60.0));

    drag(&mut h, rect.center(), vec2(120.0, 0.0));
    drag(&mut h, end, vec2(ten, 0.0));
    drag_with(&mut h, end, vec2(ten, 0.0), Modifiers::ALT);
    drag_with(&mut h, rect.center(), vec2(sixty, 0.0), Modifiers::ALT);
    key(&mut h, Modifiers::COMMAND, Key::Z);
    let dragged = take(&sent);
    assert!(
        matches!(
            dragged.as_slice(),
            [
                ClipWrite::Move { by, .. },
                ClipWrite::Trim { trim: linked, .. },
                ClipWrite::Trim { trim: alone, .. },
                ClipWrite::Paste { at, .. },
                ClipWrite::Undo,
            ] if by.0 > 10_000_000 && linked.linked && !alone.linked && at.0 > AT_NS.0 + 50_000_000
        ),
        "a move, a linked trim, an Alt trim, an Alt-drag's copy, an undo: {dragged:?}"
    );
    sent_only(&h, 5, &placed, version);
}

/// `command` run as a host's own key or button would: at the selection, the hovered item and the playhead.
fn command(h: &mut Harness<'_, State>, command: EditCommand) -> Option<EditEvent> {
    let ctx = h.ctx.clone();
    let s = h.state_mut();
    let timeline = s.timeline.as_mut().expect("shown");
    timeline.command(&ctx, &s.view, command)
}

/// A host's own keys run the clip commands through the timeline: each goes to the clip writer as the timeline's key
/// would send it, and a copy puts the clip's name on the system clipboard (TL-192).
#[test]
fn a_hosts_commands_go_to_the_clip_writer() {
    let Sending { mut h, sent, id, placed, version } = sending();
    let rect = clip_rect(&h, edit(&h)[0]).expect("on screen");
    click(&mut h, rect.center());
    let made = [
        EditCommand::Delete,
        EditCommand::RippleDelete,
        EditCommand::Duplicate,
        EditCommand::Cut,
    ]
    .map(|c| command(&mut h, c));
    assert!(made.iter().all(|e| *e == Some(EditEvent::Sent)), "each sent: {made:?}");
    let copied = h.ctx.output(|o| o.commands.clone());
    assert!(
        copied.iter().any(|c| matches!(c, egui::OutputCommand::CopyText(t) if t.contains("take 1"))),
        "the cut clip's name on the clipboard: {copied:?}"
    );
    h.state_mut().view.set_cursor(Some(Tick(350_000_000)));
    assert_eq!(command(&mut h, EditCommand::Paste), Some(EditEvent::Sent));
    let sent = take(&sent);
    assert!(
        matches!(
            sent.as_slice(),
            [
                ClipWrite::Lift { clip: a },
                ClipWrite::RippleDelete { clip: b, .. },
                ClipWrite::Duplicate { .. },
                ClipWrite::Lift { clip: c },
                ClipWrite::Paste { at: Tick(350_000_000), .. },
            ] if [a, b, c].iter().all(|s| s.item.id == id)
        ),
        "lift, ripple delete, duplicate, a cut's lift, a paste at the playhead: {sent:?}"
    );
    assert_eq!(spans(&h), placed, "the clips stay where they were");
    assert_eq!(h.state().sample.store.project().version(), version, "the project took no call");
}

/// Opens the menu of `track`'s lane with a secondary click on its head and clicks its sync lock.
fn toggle_sync_lock(h: &mut Harness<'_, State>, track: TrackId) {
    let head = timeline(h).head_rect(track).expect("the lane's head");
    let press = |pressed| egui::Event::PointerButton {
        pos: head.center(),
        button: PointerButton::Secondary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    h.event(egui::Event::PointerMoved(head.center()));
    h.event(press(true));
    h.step();
    h.event(press(false));
    h.run_steps(2);
    h.get_by_label("Sync lock").click();
    h.run_steps(2);
    key(h, Modifiers::NONE, Key::Escape);
}

/// Without a clip writer, a lane menu's sync lock is written into the layout (TL-165).
#[test]
fn the_lane_menu_writes_the_sync_lock_into_the_layout() {
    let mut h = harness();
    let [_, a1] = edit(&h);
    place(&mut h);
    toggle_sync_lock(&mut h, a1);
    let locked = |h: &Harness<'_, State>| h.state().layout.lane(a1).is_none_or(eventfull_view::LaneDef::sync_locked);
    assert!(!locked(&h), "the sound lane's lock is off");
    toggle_sync_lock(&mut h, a1);
    assert!(locked(&h), "and on again");
}

/// With a host's clip writer, a lane menu's sync lock goes to the writer as one clip edit and the layout stays: the
/// host keeps the lock with its project and lays the lane out from it (TL-192).
#[test]
fn a_clip_writer_takes_the_sync_lock() {
    let Sending { mut h, sent, placed, version, .. } = sending();
    let [_, a1] = edit(&h);
    toggle_sync_lock(&mut h, a1);
    let asked = take(&sent);
    assert!(
        matches!(asked.as_slice(), [ClipWrite::SyncLock { track, on: false }] if *track == a1),
        "the lock off: {asked:?}"
    );
    assert!(
        h.state().layout.lane(a1).is_none_or(eventfull_view::LaneDef::sync_locked),
        "the layout keeps the lock"
    );
    sent_only(&h, 1, &placed, version);
}
