//! The player over generated sources, a fake sound device and a manual wall clock: the picture against the clock and
//! the clock against the sound heard, through play, pause, seek, scrub, speeds forward with sound and back, mute, a lost
//! device, the end, a loop (TL-212); the frame source; driving a view; no thread left after the player.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::task::Poll;
use std::time::Duration;

use eventfull_picture::{FixedRate, PixelFormat};
use eventfull_player::{FakeAudioOut, OnScreen, Player, PlayerInput, PlayerSettings, VideoInput};
use eventfull_time::{AxisAnchor, Clock, ClockKey, ClockOrigin, FloatSecs, Rate, Ratio64, Tick, TickSpan};
use eventfull_view::frames::{FrameSource, PictureSize};
use eventfull_view::{ManualPlayClock, PlaySource, Selection, SlowPlay, Speed, ViewContext, ViewState, Window};
use exact_units::Magnitude;

use crate::fakes::{self, GOP, Log, RATE, Sound, Video, ordinal_of, value_tick};

const S: i64 = 1_000_000_000;
/// Against a hang only: every wait ends on a condition long before.
pub(crate) const WAIT: Duration = Duration::from_secs(60);
const STEP_S: f64 = 1.0 / 120.0;
const STEP_SAMPLES: usize = 400;
const LATENCY: u64 = 960;
const FRAMES: u64 = 300;

pub(crate) struct Rig {
    pub(crate) player: Player,
    out: Arc<FakeAudioOut>,
    wall: ManualPlayClock,
    pub(crate) log: Log,
    index: FixedRate,
    pub(crate) repainted: Receiver<()>,
}

pub(crate) fn rig(thumbs: bool) -> Rig {
    let log = Log::default();
    let video = Video::new(FRAMES, &log);
    let index = video.index;
    let length = video.info.length.expect("a length");
    let shape = eventfull_sound::SoundShape {
        rate: std::num::NonZeroU32::new(RATE).expect("not 0"),
        channels: std::num::NonZeroU16::new(1).expect("not 0"),
    };
    let out = Arc::new(FakeAudioOut::new(shape, LATENCY, WAIT));
    let wall = ManualPlayClock::new();
    let (tx, repainted) = channel();
    let tx = std::sync::Mutex::new(tx);
    let input = PlayerInput {
        video: Some(VideoInput {
            video,
            thumbs: thumbs.then(|| Video::new(FRAMES, &log)),
            index: Some(Arc::new(index)),
            fast: None,
        }),
        sound: Some(Sound::new(length, &log)),
        out: Some(Arc::clone(&out) as Arc<dyn eventfull_player::AudioOut>),
        wall: Arc::new(wall.clone()),
        clock: ClockKey(1),
        extent: None,
        settings: PlayerSettings::default(),
        repaint: Some(Arc::new(move || {
            let _gone = tx.lock().expect("not poisoned").send(());
        })),
    };
    let mut player = Player::new(input).expect("a player");
    assert!(player.wait_ready(WAIT));
    Rig { player, out, wall, log, index, repainted }
}

impl Rig {
    /// A 120th of a second: the wall clock moves, the device takes its samples, the picture catches up.
    pub(crate) fn step(&mut self) {
        self.wall.step(FloatSecs::of(STEP_S));
        self.out.play(STEP_SAMPLES);
        assert!(self.player.wait_ready(WAIT), "the picture reader caught up");
    }

    fn shown(&self) -> OnScreen {
        self.player.on_screen().expect("a frame on screen").clone()
    }

    /// The frame on screen is the clock's, and on the sound clock the clock is the sample heard.
    fn check(&mut self) {
        let t = self.player.position();
        let shown = self.shown();
        assert_eq!(ordinal_of(&shown.picture), shown.ordinal, "the picture is its frame's");
        let want = self.index.ordinal_at(t).expect("inside the video");
        let times = self.player.speed().and_then(Speed::whole).map_or(1, i8::unsigned_abs);
        if times > PlayerSettings::default().fast_above {
            assert!(shown.keyframe, "keyframes only at {times}x");
            assert!(
                shown.ordinal.abs_diff(want) <= GOP,
                "frame {} within a group of the clock's {want} at {times}x",
                shown.ordinal
            );
        } else {
            assert!(shown.ordinal.abs_diff(want) <= 1, "frame {} within one frame of the clock's {want}", shown.ordinal);
        }
        if self.player.on_sound_clock() {
            // the clock is the first sample taken but not heard: `LATENCY` back from the end of what was taken, once
            // that many of this play's samples were taken (each sample holds its tick, so they run on evenly)
            let played = self.out.played();
            let tail = played.get(played.len().saturating_sub(LATENCY as usize)..).unwrap_or_default();
            let (Some(first), Some(last)) = (tail.first(), tail.last()) else {
                return;
            };
            let span = value_tick(*last).0 - value_tick(*first).0;
            let even = (i64::try_from(LATENCY).expect("small") - 1) * S / i64::from(RATE);
            if *first > 0.0 && tail.len() == LATENCY as usize && (span - even).abs() <= 2_000 {
                let heard = value_tick(*first).0;
                assert!((t.0 - heard).abs() <= 2_000, "the clock {} is the sound heard {heard}", t.0);
            }
        }
    }

    fn steps(&mut self, n: usize) {
        for _ in 0..n {
            self.step();
            self.check();
        }
    }

    fn decoded(&self) -> Vec<u64> {
        self.log.decoded.lock().expect("not poisoned").clone()
    }

    fn clear_decoded(&self) {
        self.log.decoded.lock().expect("not poisoned").clear();
    }
}

pub(crate) fn at(o: u64) -> Tick {
    fakes::index(FRAMES).frame(o).expect("inside").span.start()
}

#[test]
fn play_pause_and_seek_follow_the_sound() {
    let mut r = rig(false);
    assert_eq!(r.shown().ordinal, 0, "paused at the first frame");
    r.player.seek(Tick(S));
    assert!(r.player.wait_ready(WAIT));
    assert_eq!(r.shown().ordinal, 30, "a seek shows the frame at its tick");

    r.player.play(Speed::FORWARD);
    r.steps(60);
    assert!(r.player.on_sound_clock(), "forward at 1 plays on the sound");
    // the sound started the device's latency ahead, so the samples heard since play are the wall's time
    let heard = (60 * STEP_SAMPLES) as u64;
    let want = Tick(S + i64::try_from(heard).expect("small") * S / i64::from(RATE));
    assert!((r.player.position().0 - want.0).abs() <= 1, "the clock is the samples heard");

    r.player.pause();
    let (t, o) = (r.player.position(), r.shown().ordinal);
    r.steps(20);
    assert_eq!((r.player.position(), r.shown().ordinal), (t, o), "paused, nothing moves");

    r.player.seek(Tick(5 * S));
    assert!(r.player.wait_ready(WAIT));
    assert_eq!(r.shown().ordinal, 150);
    r.player.play(Speed::FORWARD);
    r.steps(60);
    r.player.seek(Tick(2 * S));
    r.steps(40);
    assert!(r.player.position() > Tick(2 * S), "play goes on from a seek while playing");
}

/// Seconds a scrub waits on the wall clock before its exact frame decodes.
fn settle_s() -> f64 {
    f64::from(PlayerSettings::default().scrub_settle.get()) / 1000.0
}

/// Updates until the frame on screen stands for `ordinal`; the wall clock stays where it is.
fn until_shown(r: &mut Rig, ordinal: u64) -> OnScreen {
    loop {
        if let Some(f) = r.player.update().filter(|f| f.stands_for(ordinal)) {
            return f.clone();
        }
        r.repainted.recv_timeout(WAIT).expect("a picture arrives");
    }
}

#[test]
fn a_scrub_previews_the_keyframe_and_decodes_the_frame_once_still() {
    let mut r = rig(false);
    r.clear_decoded();
    r.player.scrub(at(219));
    let preview = until_shown(&mut r, 219);
    assert_eq!((preview.ordinal, preview.last, preview.stand_in), (210, 219, true), "the keyframe before stands in");
    assert_eq!(r.decoded(), [210], "the exact frame waits for the playhead to stand still");
    let frames = r.player.frames().expect("a player with video");
    let full = frames.full_picture(219).expect("a picture for the frame view");
    assert!(full.stand_in, "the frame view shows the keyframe as a stand-in");

    r.wall.step(FloatSecs::of(settle_s()));
    assert!(r.player.wait_ready(WAIT));
    let exact = r.shown();
    assert_eq!((exact.ordinal, exact.stand_in), (219, false));
    assert_eq!(r.decoded(), [210, 219], "then the exact frame, once");
    assert!(!frames.full_picture(219).expect("its picture").stand_in);
}

#[test]
fn a_drag_decodes_only_previews_and_the_frame_where_it_stops() {
    let mut r = rig(false);
    r.clear_decoded();
    for o in (40..=126).step_by(3) {
        r.player.scrub(at(o));
        // a 60th of a second between two moves of the hand, far below the settle
        r.wall.step(FloatSecs::of(1.0 / 60.0));
        r.player.update();
    }
    assert!(r.player.settles_in().is_some(), "the last scrub's frame waits");
    r.wall.step(FloatSecs::of(settle_s()));
    assert!(r.player.wait_ready(WAIT));
    assert_eq!(r.shown().ordinal, 124, "the latest scrub wins");
    let exact: Vec<u64> = r.decoded().into_iter().filter(|o| o % GOP != 0).collect();
    assert_eq!(exact, [124], "the drag decodes one frame that is not a keyframe");
    r.steps(5);
    assert_eq!(r.shown().ordinal, 124, "and stays");
}

#[test]
fn each_speed_keeps_the_picture_on_the_clock_and_forward_the_sound() {
    let mut r = rig(false);
    for times in [1, 2, 3, 4, 8, -1, -2, -3, -8] {
        let speed = Speed::new(times).expect("a speed");
        r.player.pause();
        r.player.seek(Tick(5 * S));
        assert!(r.player.wait_ready(WAIT));
        r.clear_decoded();
        r.player.play(speed);
        let from = r.player.position();
        r.steps(36);
        let t = r.player.position();
        assert_eq!(r.player.on_sound_clock(), times > 0, "sound forward at {times}x, none backward");
        let moved = (t.0 - from.0) as f64 / S as f64;
        // forward, the sound started the device's latency ahead: the clock moves with the wall all along
        let want = 36.0 * STEP_S * f64::from(times);
        assert!((moved - want).abs() < 1e-6, "{times}x moved {moved} s, want {want}");
        if times.unsigned_abs() > PlayerSettings::default().fast_above {
            let d = r.decoded();
            assert!(d.iter().all(|o| o % GOP == 0), "keyframes only at {times}x: {d:?}");
        }
    }
}

/// TL-154: above real time the device hears sound all along, and the sound heard is the source's at the clock, within
/// the stretch's seek window and half a frame.
#[test]
fn sound_faster_than_real_time_is_heard_at_the_clock() {
    let mut r = rig(false);
    let settings = PlayerSettings::default();
    let near = i64::from(settings.stretch_seek.get() + settings.stretch_frame.get() / 2) * S / 1000;
    for times in [2, 3, 5] {
        r.player.pause();
        r.player.seek(Tick(2 * S));
        assert!(r.player.wait_ready(WAIT));
        r.player.play(Speed::new(times).expect("a speed"));
        r.out.clear_played();
        let mut heard = 0;
        for _ in 0..60 {
            r.wall.step(FloatSecs::of(STEP_S));
            heard += r.out.play(STEP_SAMPLES);
            assert!(r.player.wait_ready(WAIT), "the picture reader caught up");
        }
        assert_eq!(heard, 60 * STEP_SAMPLES, "{times}x: every sample the device took is sound");
        let t = r.player.position();
        let played = r.out.played();
        let at_clock = played[played.len() - LATENCY as usize];
        let sound = value_tick(at_clock).0;
        assert!((sound - t.0).abs() <= near, "{times}x: the sound heard at {sound} is the clock's {}", t.0);
    }
}

#[test]
fn mute_and_a_lost_device_hand_the_clock_to_the_wall() {
    let mut r = rig(false);
    r.player.play(Speed::FORWARD);
    r.steps(10);
    assert!(r.player.on_sound_clock());
    r.player.set_muted(true);
    assert!(!r.player.on_sound_clock(), "muted: the wall clock");
    let t = r.player.position();
    r.steps(12);
    assert!((r.player.position().0 - t.0 - S / 10).abs() <= 1, "the wall moves the clock");
    r.player.set_muted(false);
    assert!(r.player.on_sound_clock());
    r.steps(10);
    r.out.fail("unplugged");
    r.steps(10);
    assert!(!r.player.on_sound_clock(), "a lost device: the wall clock");
    assert_eq!(r.player.sound_fault().map(|f| f.message.as_str()), Some("unplugged"));
    assert!(r.player.speed().is_some(), "play goes on");
}

/// Ticks of `samples` samples of sound.
fn ticks_of(samples: usize) -> i64 {
    i64::try_from(samples).expect("small") * S / i64::from(RATE)
}

#[test]
fn a_buffer_the_device_took_but_did_not_book_moves_no_clock() {
    let mut r = rig(false);
    r.player.play(Speed::FORWARD);
    r.steps(10);
    let before = r.player.position();
    // a callback halfway: the feed gave the device a buffer it has not booked yet
    assert_eq!(r.out.take(STEP_SAMPLES), STEP_SAMPLES);
    assert_eq!(r.player.position(), before, "a buffer taken but not booked is not heard");
    // the callback ends: the device books the buffer while its clock stands still
    r.out.book();
    r.out.set_latency(LATENCY + STEP_SAMPLES as u64);
    assert_eq!(r.player.position(), before, "a buffer booked is heard only once the device plays it");
    r.out.set_latency(LATENCY);
    let moved = r.player.position().0 - before.0;
    assert!((moved - ticks_of(STEP_SAMPLES)).abs() <= 1, "the device played the buffer: moved {moved}");
}

#[test]
fn a_device_clock_that_steps_back_or_stalls_holds_the_playhead() {
    let mut r = rig(false);
    r.player.play(Speed::FORWARD);
    r.steps(10);
    let before = r.player.position();
    // the device's clock steps back by two buffers
    let back = LATENCY + 2 * STEP_SAMPLES as u64;
    r.out.set_latency(back);
    assert_eq!(r.player.position(), before, "the playhead holds");
    for k in 1..=2 {
        r.step();
        assert_eq!(r.player.position(), before, "held until the device's clock passes it again: buffer {k}");
    }
    r.step();
    let moved = r.player.position().0 - before.0;
    assert!((moved - ticks_of(STEP_SAMPLES)).abs() <= 1, "then it follows the device: moved {moved}");

    // a stall: the wall moves on, the device takes nothing
    let held = r.player.position();
    for _ in 0..5 {
        r.wall.step(FloatSecs::of(STEP_S));
        r.player.update();
        assert_eq!(r.player.position(), held, "a stalled device holds the playhead");
    }
    assert!(r.player.on_sound_clock(), "a stall is not a fault until the device says so");

    // the device's clock jumps ahead by a buffer: the playhead follows it
    r.out.set_latency(back - STEP_SAMPLES as u64);
    let moved = r.player.position().0 - held.0;
    assert!((moved - ticks_of(STEP_SAMPLES)).abs() <= 1, "a jump ahead is followed: moved {moved}");
}

#[test]
fn play_stops_at_the_end_with_the_last_frame() {
    let mut r = rig(false);
    r.player.seek(at(FRAMES - 20));
    r.player.play(Speed::FORWARD);
    r.steps(120);
    assert_eq!(r.player.speed(), None, "paused at the end");
    assert_eq!(r.shown().ordinal, FRAMES - 1);
    r.player.play(Speed::new(-8).expect("a speed"));
    r.steps(160);
    assert_eq!(r.player.speed(), None, "paused at the start");
    assert_eq!(r.shown().ordinal, 0);
}

/// TL-212: a loop plays its span again and again on the sound, none of it past the span's end, the playhead never
/// outside it; backward on the wall, it wraps at the start.
#[test]
fn a_loop_plays_its_span_again_and_again_with_no_sound_past_its_end() {
    let mut r = rig(false);
    let span = TickSpan::new(Tick(2 * S), Tick(3 * S)).expect("ordered");
    r.player.seek(Tick(2 * S + S / 2));
    r.player.set_loop(Some(span));
    assert_eq!(r.player.looped(), Some(span));
    r.player.play(Speed::FORWARD);
    let (mut wraps, mut last) = (0, r.player.position());
    for _ in 0..400 {
        r.step();
        r.check();
        let t = r.player.position();
        assert!(span.start() <= t && t < span.end(), "the playhead {} inside the loop", t.0);
        wraps += usize::from(t < last);
        last = t;
    }
    assert!(wraps >= 2, "{wraps} wraps in 3.3 s of a 1 s loop");
    assert!(r.player.on_sound_clock(), "on the sound throughout");
    let past = r.out.played().into_iter().map(value_tick).filter(|t| *t >= span.end()).count();
    assert_eq!(past, 0, "no sound past the loop's end");
    assert_eq!(r.player.speed(), Some(Speed::FORWARD), "still playing");

    r.player.play(Speed::new(-2).expect("a speed"));
    wraps = 0;
    for _ in 0..200 {
        r.step();
        let t = r.player.position();
        assert!(span.start() <= t && t <= span.end(), "backward, the playhead {} inside the loop", t.0);
        wraps += usize::from(t > last);
        last = t;
    }
    assert!(wraps >= 2, "{wraps} wraps backward");
    r.player.set_loop(None);
    r.player.play(Speed::FORWARD);
    r.steps(200);
    assert!(r.player.position() > span.end(), "without the loop play goes on");
}

/// TL-212: driven by a view, the player loops the view's selection while its transport loops, and plays on past it
/// once the loop stops.
#[test]
fn the_player_loops_a_views_selection() {
    let mut r = rig(false);
    let mut view = view_of_media();
    let span = TickSpan::new(Tick(S), Tick(S + S / 2)).expect("ordered");
    view.select(Selection::range_only(span));
    assert!(view.play_loop());
    for _ in 0..200 {
        r.step();
        r.player.drive(&mut view).expect("driven");
        let t = view.cursor().expect("a playhead");
        assert!(span.start() <= t && t < span.end(), "the view's playhead {} inside the loop", t.0);
    }
    assert_eq!(r.player.looped(), Some(span));
    let past = r.out.played().into_iter().map(value_tick).filter(|t| *t >= span.end()).count();
    assert_eq!(past, 0, "no sound past the loop's end");
    let moved = TickSpan::new(Tick(4 * S), Tick(5 * S)).expect("ordered");
    view.select(Selection::range_only(moved));
    for _ in 0..30 {
        r.step();
        r.player.drive(&mut view).expect("driven");
    }
    let t = view.cursor().expect("a playhead");
    assert!(moved.start() <= t && t < moved.end(), "a new selection loops there: {}", t.0);
    assert!(view.toggle_loop());
    r.player.drive(&mut view).expect("driven");
    assert_eq!((r.player.speed(), r.player.looped()), (None, None), "stopped, no loop");
}

/// TL-397: below real time the picture keeps to the wall clock, without sound, and the view's playhead goes on between two
/// ticks; the transport says that no sound plays.
#[test]
fn slow_play_shows_the_picture_on_the_wall_clock_without_sound() {
    let slow = |times| Speed::of(Ratio64::new(1, times).expect("a ratio"), false).expect("a speed");
    let mut r = rig(false);
    let mut view = view_of_media();
    view.set_cursor(Some(Tick(S)));
    r.player.drive(&mut view).expect("driven");
    assert_eq!(view.transport().slow_play(), SlowPlay::Silent);
    view.transport_mut().play(slow(5));
    r.player.drive(&mut view).expect("driven");
    r.out.clear_played();
    for _ in 0..120 {
        r.step();
        r.player.drive(&mut view).expect("driven");
        r.check();
    }
    assert!(!r.player.on_sound_clock());
    assert!(r.out.played().iter().all(|&v| v == 0.0), "no sound");
    let gone = view.cursor_moment().expect("a playhead").lossy_since(Tick(S).into());
    assert!((gone - S as f64 / 5.0).abs() < 1.0, "a fifth of a second in a second: {gone} ns");

    view.transport_mut().play(Speed::SLOWEST);
    r.player.drive(&mut view).expect("driven");
    let from = view.cursor_moment().expect("a playhead");
    let mut before = from;
    for _ in 0..240 {
        r.step();
        r.player.drive(&mut view).expect("driven");
        let now = view.cursor_moment().expect("a playhead");
        assert!(now > before, "on by less than a tick: {before:?} to {now:?}");
        before = now;
    }
    assert!((before.lossy_since(from) - 2.0).abs() < 1e-6, "2 ns in 2 s");
    view.transport_mut().reverse();
    r.player.drive(&mut view).expect("driven");
    assert_eq!(view.cursor_moment(), Some(before), "it turns where it stands");
    for _ in 0..60 {
        r.step();
        r.player.drive(&mut view).expect("driven");
        let now = view.cursor_moment().expect("a playhead");
        assert!(now < before, "back from where it stood: {before:?} to {now:?}");
        before = now;
    }
    view.transport_mut().pause();
    r.player.drive(&mut view).expect("driven");
    assert_eq!(view.cursor_moment(), Some(before), "a pause leaves it there");
    view.transport_mut().play(Speed::FORWARD);
    r.player.drive(&mut view).expect("driven");
    assert!(r.player.on_sound_clock(), "in real time the sound plays again");
}

/// Between two calls of the player a linked view goes on by the player's own clock, the sound heard and once the device is
/// lost the wall, and stops where the player does.
#[test]
fn a_linked_view_goes_on_between_two_calls_of_the_player() {
    let mut r = rig(false);
    let ctx = ViewContext::new(ClockKey(1));
    let mut view = view_of_media();
    view.link(&ctx).expect("same clock");
    view.set_cursor(Some(Tick(S)));
    view.transport_mut().play(Speed::FORWARD);
    for _ in 0..60 {
        r.step();
        r.player.drive(&mut view).expect("driven");
    }
    let from = view.cursor().expect("a playhead").0;
    let mut before = from;
    for _ in 0..6 {
        r.wall.step(FloatSecs::of(STEP_S));
        r.out.play(STEP_SAMPLES);
        let head = ctx.get().1.playhead();
        let at = head.at.expect("a playhead").0;
        assert!(at > before && head.moves, "it plays on: {head:?} after {before}");
        before = at;
    }
    r.wall.step(FloatSecs::of(1.0));
    let head = ctx.get().1.playhead();
    assert_eq!(head.at, Some(Tick(before)), "a device that stalls holds the view too");
    r.player.drive(&mut view).expect("driven");
    let off = view.cursor().expect("a playhead").0 - before;
    assert!(off.abs() <= 1_000, "the player stands {off} ns off the view, from {from}");

    r.out.fail("gone");
    r.player.drive(&mut view).expect("driven");
    assert!(!r.player.on_sound_clock(), "the wall plays on");
    let from = view.cursor().expect("a playhead").0;
    r.wall.step(FloatSecs::of(0.1));
    let head = ctx.get().1.playhead();
    assert!((head.at.expect("a playhead").0 - from - S / 10).abs() <= 1_000, "{head:?} from {from}");
    assert!(head.moves, "it plays on");

    r.wall.step(FloatSecs::of(60.0));
    let last = Tick(r.player.extent().end().0 - 1);
    let head = ctx.get().1.playhead();
    assert_eq!((head.at, head.moves), (Some(last), false), "at the last tick of the media");

    view.transport_mut().pause();
    r.player.drive(&mut view).expect("driven");
    let head = ctx.get().1.playhead();
    assert_eq!((head.at, head.moves), (view.cursor(), false), "paused: where the player stands");
}

pub(crate) fn view_of_media() -> ViewState {
    let clock =
        Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Free, Rate::new(Magnitude::pow10(9)), "media".to_owned()).expect("valid");
    let window = Window::new(AxisAnchor::new(ClockKey(1), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(10.0)).expect("valid");
    ViewState::new(clock, window).expect("same clock")
}

#[test]
fn the_frame_source_gives_the_frame_on_screen_and_thumbnails() {
    let mut r = rig(true);
    let frames = r.player.frames().expect("a player with video");
    r.player.seek(at(42));
    assert!(r.player.wait_ready(WAIT));
    let shown = r.shown();
    let full = frames.picture(42, PictureSize::Full).expect("the frame on screen");
    assert!(Arc::ptr_eq(&full, &shown.picture), "the same Arc, uploaded once");
    assert_eq!(frames.poll_frame_at(at(42)).map(|f| f.map(|f| f.ordinal)), Poll::Ready(Some(42)));

    let thumb = PictureSize::Thumb { height_px: 40 };
    assert!(frames.picture(10, thumb).is_none(), "asked, not decoded yet");
    let picture = loop {
        if let Some(p) = frames.picture(10, thumb) {
            break p;
        }
        r.repainted.recv_timeout(WAIT).expect("a repaint when a thumbnail arrives");
    };
    assert_eq!((picture.width(), picture.height(), picture.format()), (72, 40, PixelFormat::I420));
    assert_eq!(picture.planes()[0].data[0], 10, "frame 10's thumbnail");
}

#[test]
fn thumbnails_of_a_group_decode_in_one_read_and_a_keyframe_alone() {
    let r = rig(true);
    let (arrived, at_gate) = channel();
    let (open, gate) = channel();
    *r.log.gate.lock().expect("not poisoned") = Some((arrived, gate));
    let frames = r.player.frames().expect("a player with video");
    let thumb = PictureSize::Thumb { height_px: 40 };
    assert!(frames.picture(5, thumb).is_none());
    at_gate.recv_timeout(WAIT).expect("the reader took frame 5");
    // a keyframe every 30: 31 to 50 share the group from 30, 60 starts the next
    for o in [31, 40, 60, 50, 35] {
        assert!(frames.picture(o, thumb).is_none(), "asked, not decoded yet");
    }
    open.send(()).expect("the reader waits");
    let all = [5, 31, 35, 40, 50, 60];
    while !all.iter().all(|o| frames.picture(*o, thumb).is_some()) {
        r.repainted.recv_timeout(WAIT).expect("a repaint when a thumbnail arrives");
    }
    let reads = r.log.reads.lock().expect("not poisoned").clone();
    assert_eq!(reads, [(false, vec![5]), (false, vec![31, 35, 40, 50]), (true, vec![60])]);
}

#[test]
fn no_thread_outlives_the_player() {
    let mut r = rig(true);
    let frames = r.player.frames().expect("a player with video");
    let _asked = frames.picture(3, PictureSize::Thumb { height_px: 30 });
    r.player.play(Speed::FORWARD);
    r.steps(5);
    let Rig { player, log, out, .. } = r;
    assert_eq!(*log.dropped.lock().expect("not poisoned"), 0);
    drop(player);
    assert_eq!(*log.dropped.lock().expect("not poisoned"), 3, "each reader's source dropped as its thread ended");
    assert!(!out.is_started(), "the device let go of the feed");
    assert_eq!(frames.index().len(), FRAMES, "the frame source outlives the player without a thread");
    assert!(frames.picture(4, PictureSize::Thumb { height_px: 30 }).is_none(), "asked of no reader");
}

#[test]
fn the_player_drives_a_view_as_its_host() {
    let mut r = rig(false);
    let clock =
        Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Free, Rate::new(Magnitude::pow10(9)), "media".to_owned()).expect("valid");
    let window = Window::new(AxisAnchor::new(ClockKey(1), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(4.0)).expect("valid");
    let mut view = ViewState::new(clock, window).expect("same clock");
    r.player.drive(&mut view).expect("driven");
    assert_eq!(view.transport().source(), PlaySource::Host);
    assert_eq!(view.cursor(), Some(Tick(0)));

    view.transport_mut().play(Speed::FORWARD);
    for _ in 0..30 {
        r.step();
        r.player.drive(&mut view).expect("driven");
        r.check();
        assert_eq!(view.cursor(), Some(r.player.position()), "the playhead is the player's");
    }
    assert_eq!(r.player.speed(), Some(Speed::FORWARD));

    view.set_cursor(Some(Tick(3 * S)));
    r.player.drive(&mut view).expect("driven");
    assert!(r.player.wait_ready(WAIT));
    assert_eq!(r.shown().ordinal, 90, "a click seeks");
    view.transport_mut().forward();
    r.player.drive(&mut view).expect("driven");
    assert_eq!(r.player.speed().and_then(Speed::whole), Some(2), "L steps one times faster");
    view.transport_mut().pause();
    r.player.drive(&mut view).expect("driven");
    assert_eq!(r.player.speed(), None, "K pauses");

    view.set_cursor(Some(Tick(9 * S + S / 2)));
    view.transport_mut().play(Speed::FORWARD);
    for _ in 0..80 {
        r.step();
        r.player.drive(&mut view).expect("driven");
    }
    assert_eq!(view.transport().playing(), None, "the end pauses the view's transport");
}

/// 18dec-1810: a cursor put in another view of the context while the player plays is a seek, never overwritten by the
/// playhead the player drove before: the views a host draws after the drive see the click stand.
#[test]
fn a_cursor_put_in_a_linked_view_while_playing_seeks() {
    let mut r = rig(false);
    let mut view = view_of_media();
    let mut other = view_of_media();
    let ctx = ViewContext::new(view.clock().key());
    view.link(&ctx).expect("same clock");
    other.link(&ctx).expect("same clock");
    view.transport_mut().play(Speed::FORWARD);
    for _ in 0..30 {
        r.step();
        r.player.drive(&mut view).expect("driven");
        other.sync();
    }
    let played = r.player.position();
    assert!(played > Tick(0), "playing");
    other.set_cursor(Some(Tick(6 * S)));
    r.step();
    r.player.drive(&mut view).expect("driven");
    other.sync();
    let p = r.player.position();
    assert!(
        (p.0 - 6 * S).abs() < S / 10,
        "the player plays from the other view's cursor, not on from {played:?}: {p:?}"
    );
    assert_eq!(view.cursor(), Some(p), "the driven view's cursor is the playhead");
    assert_eq!(other.cursor(), Some(p), "the other view's cursor stands at its click");
    for _ in 0..10 {
        r.step();
        r.player.drive(&mut view).expect("driven");
    }
    assert!(r.player.position() > p, "play goes on from the cursor");
}

/// A fixed-rate index whose length grows, as a scan of a file being written does.
struct Growing {
    rate: FixedRate,
    len: std::sync::atomic::AtomicU64,
}

impl eventfull_picture::FrameIndex for Growing {
    fn len(&self) -> u64 {
        self.len.load(std::sync::atomic::Ordering::Acquire)
    }

    fn frame(&self, ordinal: u64) -> Option<eventfull_picture::FrameRef> {
        (ordinal < self.len()).then(|| self.rate.frame(ordinal)).flatten()
    }

    fn ordinal_at(&self, t: Tick) -> Option<u64> {
        self.rate.ordinal_at(t).map(|o| o.min(self.len().saturating_sub(1)))
    }
}

#[test]
fn the_player_follows_an_index_that_grows() {
    let log = Log::default();
    let index = Arc::new(Growing { rate: fakes::index(FRAMES), len: 100.into() });
    let wall = ManualPlayClock::new();
    let mut player = Player::new(PlayerInput::<_, Sound> {
        video: Some(VideoInput {
            video: Video::new(FRAMES, &log),
            thumbs: None,
            index: Some(Arc::clone(&index) as Arc<dyn eventfull_picture::FrameIndex>),
            fast: None,
        }),
        sound: None,
        out: None,
        wall: Arc::new(wall.clone()),
        clock: ClockKey(1),
        extent: None,
        settings: PlayerSettings::default(),
        repaint: None,
    })
    .expect("a player");
    let end_of = |len: u64| index.rate.frame(len - 1).expect("inside").span.end();
    assert_eq!(player.extent().end(), end_of(100), "the extent of the frames indexed");
    player.seek(Tick(9 * S));
    assert!(player.wait_ready(WAIT));
    assert_eq!(player.on_screen().map(|f| f.ordinal), Some(99), "a seek past the index shows its last frame");

    index.len.store(FRAMES, std::sync::atomic::Ordering::Release);
    assert_eq!(player.extent().end(), end_of(FRAMES), "the extent grows with the index");
    player.seek(Tick(9 * S));
    assert!(player.wait_ready(WAIT));
    assert_eq!(player.on_screen().map(|f| f.ordinal), Some(270), "a seek into the grown part");
    player.play(Speed::FORWARD);
    for _ in 0..30 {
        wall.step(FloatSecs::of(STEP_S));
        assert!(player.wait_ready(WAIT));
    }
    let shown = player.on_screen().expect("a frame on screen").ordinal;
    assert!(shown > 270, "playing goes on into the grown part: {shown}");
}

#[test]
fn playing_on_follows_the_index_as_it_grows() {
    let log = Log::default();
    let index = Arc::new(Growing { rate: fakes::index(FRAMES), len: 100.into() });
    let wall = ManualPlayClock::new();
    let mut player = Player::new(PlayerInput::<_, Sound> {
        video: Some(VideoInput {
            video: Video::new(FRAMES, &log),
            thumbs: None,
            index: Some(Arc::clone(&index) as Arc<dyn eventfull_picture::FrameIndex>),
            fast: None,
        }),
        sound: None,
        out: None,
        wall: Arc::new(wall.clone()),
        clock: ClockKey(1),
        extent: None,
        settings: PlayerSettings::default(),
        repaint: None,
    })
    .expect("a player");
    player.play(Speed::FORWARD);
    // two seconds: frame 60 of the 100 indexed, the reader ahead of it
    for _ in 0..240 {
        wall.step(FloatSecs::of(STEP_S));
        assert!(player.wait_ready(WAIT));
    }
    // the scan reads on while the picture plays, past the index's end when the play began
    index.len.store(FRAMES, std::sync::atomic::Ordering::Release);
    for _ in 0..480 {
        wall.step(FloatSecs::of(STEP_S));
        assert!(player.wait_ready(WAIT));
        let want = index.rate.ordinal_at(player.position()).expect("inside the video");
        let shown = player.on_screen().expect("a frame on screen").ordinal;
        assert!(shown.abs_diff(want) <= 1, "frame {shown} within one frame of the clock's {want}");
    }
    assert_eq!(player.speed(), Some(Speed::FORWARD), "play goes on into the grown part");
}

/// TL-359: driven by a view that plays to a recorded stretch's end, the player pauses there with no sound past it and
/// goes on to the next one when asked again; backward it pauses at the start.
#[test]
fn the_player_stops_at_the_end_of_a_views_stretch() {
    let mut r = rig(false);
    let mut v = view_of_media();
    let spans = [(1, 2), (3, 4)].map(|(a, b)| TickSpan::new(Tick(a * S), Tick(b * S)).expect("ordered"));
    v.set_stretches(&Arc::new(spans.into_iter().collect()));
    let mut play = |v: &mut ViewState| {
        assert!(v.play_stretch().expect("a view with a cursor"), "there are stretches");
        for _ in 0..400 {
            r.step();
            r.player.drive(v).expect("drive");
            if v.transport().playing().is_none() {
                break;
            }
        }
        v.cursor()
    };
    v.set_cursor(Some(Tick(S + S / 2)));
    assert_eq!(play(&mut v), Some(Tick(2 * S)), "the end of the one under the playhead");
    assert_eq!(play(&mut v), Some(Tick(4 * S)), "then of the next one");
    v.transport_mut().play(Speed::REVERSE);
    assert_eq!(play(&mut v), Some(Tick(3 * S)), "backward, its start");
    let past = |t: &Tick| (2 * S..2 * S + S / 10).contains(&t.0);
    let heard = r.out.played().into_iter().map(value_tick).filter(past).count();
    assert!(heard > 0, "the second play goes over the gap: the recording under it is one sound");
}
