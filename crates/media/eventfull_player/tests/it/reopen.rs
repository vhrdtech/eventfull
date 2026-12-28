//! A lost sound device opened again (TL-385): the picture goes on by the wall clock at every frame, and the sound of the
//! device that comes back joins it at the playhead, whatever its rate and channels.

use std::num::{NonZeroU16, NonZeroU32};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use eventfull_player::{
    AudioFault, AudioOut, DEVICE_RETRY, DEVICE_STALL, DevicePace, Extent, OpenAudio, PacedAudioOut, Player, PlayerInput, PlayerSettings,
    VideoInput,
};
use eventfull_sound::SoundShape;
use eventfull_time::{ClockKey, FloatSecs, Tick, TickSpan, Ticks};
use eventfull_view::{ManualPlayClock, Speed};
use exact_units::Millis;

use crate::fakes::{Log, RATE, Sound, Video, index, ordinal_of, value_tick};

const S: i64 = 1_000_000_000;
/// Against a hang only: every wait ends on a condition long before.
const WAIT: Duration = Duration::from_secs(60);
/// A frame of the host's display, in milliseconds.
const FRAME_MS: u32 = 16;
const FRAME: i64 = FRAME_MS as i64 * 1_000_000;
/// The share of a frame the playhead may run off the wall's pace while it joins the sound.
const SLEW: f64 = 0.1;
/// Two samples of the slowest rate used, in ticks.
const NEAR: i64 = 2 * S / 44_100;
/// How far the picture may be from the sound heard, from the first sample heard on.
const SYNC_MAX: i64 = 40_000_000;
/// Length of the video and the sound.
const LENGTH_S: i64 = 16;

fn shape(rate: u32, channels: u16) -> SoundShape {
    SoundShape {
        rate: NonZeroU32::new(rate).expect("not 0"),
        channels: NonZeroU16::new(channels).expect("not 0"),
    }
}

/// A device as an HDMI output is: it calls back 80 ms after its start, takes 10 ms at a time, holds 50 ms, and says its
/// latency 7 ms wrong.
fn pace() -> DevicePace {
    DevicePace {
        start_latency: FloatSecs::of(0.080),
        callback_samples: 480,
        delay: FloatSecs::of(0.050),
        misreport: FloatSecs::of(0.007),
    }
}

/// The PC's sound outputs: what is plugged in now, and every device opened so far.
struct Outputs {
    wall: ManualPlayClock,
    plugged: Mutex<Option<(SoundShape, DevicePace)>>,
    opened: Mutex<Vec<Arc<PacedAudioOut>>>,
    tries: Mutex<u32>,
}

impl Outputs {
    fn plug(&self, shape: SoundShape, pace: DevicePace) {
        *self.plugged.lock().expect("not poisoned") = Some((shape, pace));
    }

    fn open(&self) -> Result<Arc<dyn AudioOut>, AudioFault> {
        *self.tries.lock().expect("not poisoned") += 1;
        let Some((shape, pace)) = *self.plugged.lock().expect("not poisoned") else {
            return Err(AudioFault { message: "no such sound output device".to_owned() });
        };
        let out = Arc::new(PacedAudioOut::new(shape, pace, Arc::new(self.wall.clone()), WAIT));
        self.opened.lock().expect("not poisoned").push(Arc::clone(&out));
        Ok(out)
    }

    fn tries(&self) -> u32 {
        *self.tries.lock().expect("not poisoned")
    }

    fn last(&self) -> Arc<PacedAudioOut> {
        Arc::clone(self.opened.lock().expect("not poisoned").last().expect("a device was opened"))
    }

    /// The output is pulled: the device that plays fails, and no other is there.
    fn pull(&self) {
        *self.plugged.lock().expect("not poisoned") = None;
        self.last().fail("the output is gone");
    }

    fn opener(self: &Arc<Self>) -> OpenAudio {
        let outputs = Arc::clone(self);
        Arc::new(move || outputs.open())
    }
}

struct Rig {
    player: Player,
    outputs: Arc<Outputs>,
    /// The extent's end, while the extent is live.
    end: Arc<AtomicI64>,
}

/// How a [Rig] is made.
struct Plan {
    settings: PlayerSettings,
    /// The extent is live and ends so many seconds in; none for a finished recording.
    live_s: Option<i64>,
    sound_s: i64,
    plugged: bool,
}

impl Default for Plan {
    fn default() -> Self {
        Self {
            settings: PlayerSettings::default(),
            live_s: None,
            sound_s: LENGTH_S,
            plugged: true,
        }
    }
}

fn rig(plan: &Plan) -> Rig {
    let wall = ManualPlayClock::new();
    wall.step(FloatSecs::of(100.0));
    let outputs = Arc::new(Outputs {
        wall: wall.clone(),
        plugged: Mutex::new(plan.plugged.then(|| (shape(RATE, 1), pace()))),
        opened: Mutex::default(),
        tries: Mutex::default(),
    });
    let frames = u64::try_from(LENGTH_S * 30).expect("small");
    let log = Log::default();
    let mut sound = Sound::new(Ticks(plan.sound_s * S), &log);
    sound.any_shape = true;
    let live = plan.live_s.is_some();
    let end = Arc::new(AtomicI64::new(plan.live_s.unwrap_or(LENGTH_S) * S));
    let extent_end = Arc::clone(&end);
    let mut player = Player::new(PlayerInput {
        video: Some(VideoInput {
            video: Video::new(frames, &log),
            thumbs: None,
            index: Some(Arc::new(index(frames))),
            fast: None,
        }),
        sound: Some(SoundTo { sound, end: Tick(plan.sound_s * S) }),
        out: plan.plugged.then(|| outputs.open().expect("an output is there")),
        wall: Arc::new(wall),
        clock: ClockKey(1),
        extent: Some(Arc::new(move || Extent {
            span: TickSpan::new(Tick(0), Tick(extent_end.load(Ordering::Acquire))).expect("a span"),
            live,
        })),
        settings: plan.settings,
        repaint: None,
    })
    .expect("a player");
    player.reopen_with(outputs.opener()).expect("a thread");
    assert!(player.wait_ready(WAIT));
    Rig { player, outputs, end }
}

/// A [Sound] that ends at `end`.
struct SoundTo {
    sound: Sound,
    end: Tick,
}

impl eventfull_sound::SoundRead for SoundTo {
    type Error = crate::fakes::Refused;
    type Stream<'r> = crate::fakes::Stream;

    fn info(&self) -> &eventfull_sound::AudioInfo {
        self.sound.info()
    }

    fn sound(&mut self, span: TickSpan, shape: SoundShape) -> Result<Self::Stream<'_>, Self::Error> {
        let end = span.end().min(self.end).max(span.start());
        self.sound.sound(TickSpan::new(span.start(), end).expect("in order"), shape)
    }
}

impl Rig {
    /// A frame of the display passes: the devices call back as the wall clock goes, then the player looks.
    fn frame(&mut self) {
        for _ in 0..FRAME_MS {
            self.outputs.wall.step(FloatSecs::of(0.001));
            let opened = self.outputs.opened.lock().expect("not poisoned").clone();
            for out in opened {
                out.run();
            }
        }
        self.settle();
    }

    /// The player looks until its threads have nothing left to do at this time: a try answered, the sound that joins read.
    fn settle(&mut self) {
        for _ in 0..3 {
            self.player.update();
            assert!(self.player.wait_device(WAIT), "the device's thread and the sound reader go on");
        }
        assert!(self.player.wait_ready(WAIT), "the picture reader goes on");
    }

    /// `n` frames of play at `times`: at each one the playhead moves by its time, the picture is the playhead's, and any
    /// sound heard is the picture's.
    fn plays(&mut self, case: &str, n: usize, times: i64) {
        let index = index(u64::try_from(LENGTH_S * 30).expect("small"));
        for k in 0..n {
            let before = self.player.position();
            self.frame();
            let t = self.player.position();
            let off = (t.0 - before.0 - FRAME * times).abs();
            assert!(
                off as f64 <= (FRAME * times) as f64 * SLEW + NEAR as f64,
                "{case}: frame {k} moves the playhead from {} to {}",
                before.0,
                t.0
            );
            let shown = self.player.on_screen().expect("a picture");
            assert_eq!(
                Some(ordinal_of(&shown.picture)),
                index.ordinal_at(t),
                "{case}: frame {k} shows the playhead's picture"
            );
            if self.player.on_sound_clock()
                && let Some(heard) = self.outputs.last().hearing().filter(|v| *v > 0.0)
            {
                let gap = (t.0 - value_tick(heard).0).abs();
                assert!(gap <= SYNC_MAX, "{case}: frame {k}: the picture is {gap} ticks from the sound heard");
            }
        }
    }

    /// The device that plays now is the clock, and the picture is at the very sound heard.
    fn is_in_sync(&mut self, case: &str) {
        assert!(self.player.on_sound_clock(), "{case}: the device is the clock");
        assert!(self.player.sound_fault().is_none(), "{case}: no fault is left");
        let heard = value_tick(self.outputs.last().hearing().expect("sound heard")).0;
        let t = self.player.position().0;
        assert!((t - heard).abs() <= NEAR, "{case}: the playhead {t} is the sound heard {heard}");
    }
}

/// Frames in a second and a half: a try comes, the device starts, and the gap its latency was wrong by closes.
const REJOINED: usize = 94;

#[test]
fn a_device_lost_in_play_comes_back_at_the_playhead() {
    let mut r = rig(&Plan::default());
    r.player.play(Speed::FORWARD);
    r.plays("before", 60, 1);
    r.is_in_sync("before");
    r.outputs.pull();
    r.plays("lost", 150, 1);
    assert!(!r.player.on_sound_clock(), "the wall clock is the clock");
    assert_eq!(r.player.sound_fault().map(|f| f.message.as_str()), Some("no such sound output device"));
    r.outputs.plug(shape(RATE, 1), pace());
    r.plays("back", REJOINED, 1);
    r.is_in_sync("back");
}

#[test]
fn a_device_of_another_rate_and_channels_takes_over() {
    let mut r = rig(&Plan::default());
    r.player.play(Speed::FORWARD);
    r.plays("before", 60, 1);
    for (rate, channels) in [(44_100, 2), (96_000, 6), (RATE, 1)] {
        let case = format!("{rate} Hz, {channels} channels");
        r.outputs.pull();
        r.plays(&case, 10, 1);
        r.outputs.plug(shape(rate, channels), pace());
        r.plays(&case, 2 * REJOINED, 1);
        r.is_in_sync(&case);
        assert_eq!(r.outputs.last().shape(), shape(rate, channels), "{case}: the new device plays");
    }
}

#[test]
fn a_device_lost_while_paused_is_there_when_play_goes_on() {
    let mut r = rig(&Plan::default());
    r.player.play(Speed::FORWARD);
    r.plays("before", 60, 1);
    r.player.pause();
    let t = r.player.position();
    r.outputs.pull();
    r.frame();
    assert!(r.player.sound_fault().is_some(), "the loss is seen while paused");
    let next = r.player.reopens_in().expect("a try waits");
    assert!(
        next <= Duration::from_millis(u64::from(DEVICE_RETRY.get())),
        "the next try comes within the retry: {next:?}"
    );
    r.outputs.plug(shape(44_100, 2), pace());
    for _ in 0..REJOINED {
        r.frame();
    }
    assert!(r.player.sound_fault().is_none(), "the device is back");
    assert_eq!(r.player.reopens_in(), None, "no try waits");
    assert_eq!(r.player.position(), t, "paused all along");
    r.player.play(Speed::FORWARD);
    r.plays("after", REJOINED, 1);
    r.is_in_sync("after");
}

#[test]
fn play_starts_without_a_device_and_gets_its_sound_later() {
    let mut r = rig(&Plan { plugged: false, ..Plan::default() });
    r.player.play(Speed::FORWARD);
    r.plays("no device", 100, 1);
    assert!(r.player.sound_fault().is_some(), "it says why there is no sound");
    r.outputs.plug(shape(RATE, 2), pace());
    r.plays("a device came", REJOINED, 1);
    r.is_in_sync("a device came");
}

#[test]
fn a_device_lost_again_while_its_sound_joins_comes_back_again() {
    let mut r = rig(&Plan::default());
    r.player.play(Speed::FORWARD);
    r.plays("before", 60, 1);
    // lost before it called back, while it holds the first sound, and once it is the clock
    for frames in [2, 6, 40] {
        let case = format!("lost {frames} frames after it came back");
        r.outputs.pull();
        r.plays(&case, 70, 1);
        r.outputs.plug(shape(RATE, 1), pace());
        let opened = r.outputs.opened.lock().expect("not poisoned").len();
        while r.outputs.opened.lock().expect("not poisoned").len() == opened {
            r.plays(&case, 1, 1);
        }
        r.plays(&case, frames, 1);
    }
    r.plays("back at last", REJOINED, 1);
    r.is_in_sync("back at last");
}

/// A sound server without an output opens a stream that nobody plays: the picture does not wait for it.
#[test]
fn a_device_that_takes_no_samples_holds_nothing_up() {
    let mut r = rig(&Plan::default());
    r.player.play(Speed::FORWARD);
    r.plays("before", 60, 1);
    r.outputs.pull();
    let never = DevicePace { start_latency: FloatSecs::of(1e6), ..pace() };
    r.outputs.plug(shape(RATE, 1), never);
    r.plays("a dead device", 120, 1);
    assert!(!r.player.on_sound_clock(), "the wall clock is the clock");
    r.outputs.pull();
    r.outputs.plug(shape(RATE, 1), pace());
    r.plays("a device that plays", REJOINED, 1);
    r.is_in_sync("a device that plays");
}

/// A removed output stops first and fails seconds later: the picture stands for the stall allowed and no longer.
#[test]
fn a_device_that_stalls_is_passed_before_it_fails() {
    let mut r = rig(&Plan::default());
    r.player.play(Speed::FORWARD);
    r.plays("before", 60, 1);
    let stall = usize::try_from(DEVICE_STALL.get() / FRAME_MS).expect("small") + 6;
    // one that goes on by itself, then one that is gone
    for goes_on in [true, false] {
        let case = if goes_on { "a hiccup" } else { "gone" };
        r.outputs.last().freeze(true);
        for _ in 0..stall {
            r.frame();
        }
        assert!(!r.player.on_sound_clock(), "{case}: the wall clock took over");
        assert!(r.player.sound_fault().is_none(), "{case}: the device said nothing");
        r.plays(case, 40, 1);
        if goes_on {
            r.outputs.last().freeze(false);
        } else {
            r.outputs.pull();
            r.outputs.plug(shape(44_100, 2), pace());
        }
        r.plays(case, REJOINED, 1);
        r.is_in_sync(case);
    }
}

#[test]
fn a_try_comes_each_retry_and_none_once_the_device_plays() {
    let mut r = rig(&Plan::default());
    assert_eq!(r.outputs.tries(), 1);
    r.outputs.pull();
    r.settle();
    assert_eq!(r.outputs.tries(), 2, "the first try comes at once");
    let retry_frames = DEVICE_RETRY.get() / FRAME_MS;
    for _ in 0..3 * retry_frames + 6 {
        r.frame();
    }
    assert_eq!(r.outputs.tries(), 5, "then one each retry");
    r.outputs.plug(shape(RATE, 1), pace());
    for _ in 0..3 * retry_frames {
        r.frame();
    }
    assert_eq!(r.outputs.tries(), 6, "none once a device is there");
}

/// A live stream with a refill, as a TV plays it, 10 s behind the edge: once play goes on it never stands for the device.
#[test]
fn a_live_stream_goes_on_while_its_device_comes_back() {
    let settings = PlayerSettings { live_refill: Millis::new(2_000), ..PlayerSettings::default() };
    let mut r = rig(&Plan { settings, live_s: Some(15), ..Plan::default() });
    r.player.go_live(Ticks(10 * S));
    // the first start stands until picture and sound are read ahead
    while !r.player.on_sound_clock() {
        r.settle();
        std::thread::yield_now();
    }
    r.plays("before", 60, 1);
    r.outputs.pull();
    r.plays("lost", 70, 1);
    r.outputs.plug(shape(44_100, 2), pace());
    r.plays("back", REJOINED, 1);
    r.is_in_sync("back");
    assert_eq!(r.player.waiting(), None);
}

/// Nearer to a live edge than the device's latency no sound can be heard in time: it starts late there, as play does.
#[test]
fn a_device_comes_back_at_a_live_edge() {
    let mut r = rig(&Plan { live_s: Some(4), ..Plan::default() });
    let grow = |r: &Rig| r.end.fetch_add(FRAME, Ordering::AcqRel);
    r.player.seek(Tick(4 * S));
    r.player.play(Speed::FORWARD);
    r.outputs.pull();
    for _ in 0..20 {
        grow(&r);
        r.frame();
    }
    r.outputs.plug(shape(RATE, 1), pace());
    for _ in 0..REJOINED {
        grow(&r);
        r.frame();
    }
    assert!(r.player.on_sound_clock(), "the sound plays at the edge");
    let heard = value_tick(r.outputs.last().hearing().expect("sound heard")).0;
    assert!((r.player.position().0 - heard).abs() <= SYNC_MAX, "in sync");
}

#[test]
fn fast_play_mute_and_a_seek_keep_the_sound_that_comes_back() {
    let mut r = rig(&Plan::default());
    r.player.play(Speed::new(2).expect("a speed"));
    r.plays("2 times", 40, 2);
    r.outputs.pull();
    r.plays("2 times, lost", 10, 2);
    r.outputs.plug(shape(RATE, 1), pace());
    r.plays("2 times, back", REJOINED, 2);
    assert!(r.player.on_sound_clock(), "sound at 2 times");

    r.player.play(Speed::FORWARD);
    r.player.set_muted(true);
    r.outputs.pull();
    r.outputs.plug(shape(RATE, 1), pace());
    r.plays("muted, back", REJOINED, 1);
    assert!(!r.player.on_sound_clock(), "muted");
    r.player.set_muted(false);
    r.plays("unmuted", REJOINED, 1);
    r.is_in_sync("unmuted");

    r.outputs.pull();
    r.plays("lost before a seek", 70, 1);
    r.outputs.plug(shape(RATE, 1), pace());
    while r.player.sound_fault().is_some() {
        r.plays("until a device came", 1, 1);
    }
    r.player.seek(Tick(2 * S));
    r.settle();
    r.plays("a seek while the sound joins", REJOINED, 1);
    r.is_in_sync("a seek while the sound joins");
}

#[test]
fn a_device_that_comes_back_after_the_sound_is_over_leaves_the_wall_clock() {
    let mut r = rig(&Plan { sound_s: 2, ..Plan::default() });
    r.player.play(Speed::FORWARD);
    r.plays("before", 60, 1);
    r.outputs.pull();
    r.plays("lost", 90, 1);
    r.outputs.plug(shape(RATE, 1), pace());
    r.plays("back", REJOINED, 1);
    assert!(!r.player.on_sound_clock(), "no sound is left to play");
    assert!(r.player.sound_fault().is_none());
}

/// A device may take seconds to open: a player dropped meanwhile does not wait for it, and the one lost is gone before.
#[test]
fn a_player_dropped_during_a_try_does_not_wait_and_the_lost_device_goes_first() {
    let mut r = rig(&Plan { plugged: false, ..Plan::default() });
    let made: Arc<Mutex<Option<Weak<PacedAudioOut>>>> = Arc::default();
    let (arrived, arrives) = channel();
    let (open, opens) = channel::<()>();
    let opens = Mutex::new(opens);
    let wall = r.outputs.wall.clone();
    let last = Arc::clone(&made);
    let opener: OpenAudio = Arc::new(move || {
        let mut last = last.lock().expect("not poisoned");
        let before_is_gone = last.as_ref().is_none_or(|l| l.strong_count() == 0);
        arrived.send(before_is_gone).expect("the test waits");
        // an error: the test is over
        opens.lock().expect("not poisoned").recv().ok();
        let out = Arc::new(PacedAudioOut::new(shape(RATE, 1), pace(), Arc::new(wall.clone()), WAIT));
        *last = Some(Arc::downgrade(&out));
        Ok(out as Arc<dyn AudioOut>)
    });
    r.player.reopen_with(opener).expect("a thread");
    r.player.update();
    assert!(arrives.recv_timeout(WAIT).expect("a try"));
    open.send(()).expect("the opener waits");
    assert!(r.player.wait_device(WAIT));
    r.player.update();
    assert!(r.player.sound_fault().is_none(), "the device is there");
    let first = made.lock().expect("not poisoned").as_ref().and_then(Weak::upgrade).expect("the device plays");
    first.fail("the output is gone");
    drop(first);
    r.outputs.wall.step(FloatSecs::of(2.0));
    r.player.update();
    assert!(
        arrives.recv_timeout(WAIT).expect("another try"),
        "the lost device is let go before the next is opened"
    );
    // the try waits for the test, which drops the player first
    drop(r);
    open.send(()).expect("the opener waits still");
}
