//! Play after a pause on a device that keeps a real one's time: from the press the wall clock moves the playhead, it
//! never stands or steps, and once the sound is heard it joins the sound, the two on one clock.

use std::num::{NonZeroU16, NonZeroU32};
use std::sync::Arc;
use std::time::Duration;

use eventfull_player::{AudioOut, DevicePace, Extent, NoVideo, PacedAudioOut, Player, PlayerInput, PlayerSettings};
use eventfull_sound::SoundShape;
use eventfull_time::{ClockKey, FloatSecs, Tick, TickSpan, Ticks};
use eventfull_view::{ManualPlayClock, PlayClock, Speed};

use crate::fakes::{Log, RATE, Sound, value_tick};

const S: i64 = 1_000_000_000;
/// Against a hang only: every wait ends on a condition long before.
const WAIT: Duration = Duration::from_secs(60);
/// A frame of a 60 Hz display.
const FRAME_S: f64 = 1.0 / 60.0;
/// Frames looked at after each press: two seconds.
const FRAMES: usize = 120;
/// The share of the time played the playhead may run off the wall's pace while it joins the sound.
const SLEW: f64 = 0.1;
/// A sample of sound, in ticks: how near the playhead is to the sound heard once joined.
const SAMPLE: i64 = S / RATE as i64;

/// A device whose first callback comes 30 ms after it starts, a period of 10 ms, two periods queued, its latency
/// estimate `misreport_s` off.
fn pace(misreport_s: f64) -> DevicePace {
    DevicePace {
        start_latency: FloatSecs::of(0.030),
        callback_samples: 480,
        delay: FloatSecs::of(0.020),
        misreport: FloatSecs::of(misreport_s),
    }
}

struct Paced {
    player: Player,
    out: Arc<PacedAudioOut>,
    wall: ManualPlayClock,
}

/// A player over 16 s of sound, `live` as a run still written is, on a device keeping `pace`.
fn paced(pace: DevicePace, live: bool) -> Paced {
    let shape = SoundShape {
        rate: NonZeroU32::new(RATE).expect("not 0"),
        channels: NonZeroU16::new(1).expect("not 0"),
    };
    let wall = ManualPlayClock::new();
    wall.step(FloatSecs::of(100.0));
    let out = Arc::new(PacedAudioOut::new(shape, pace, Arc::new(wall.clone()), WAIT));
    let player = Player::new(PlayerInput::<NoVideo, Sound> {
        video: None,
        sound: Some(Sound::new(Ticks(16 * S), &Log::default())),
        out: Some(Arc::clone(&out) as Arc<dyn AudioOut>),
        wall: Arc::new(wall.clone()),
        clock: ClockKey(1),
        extent: Some(Arc::new(move || Extent {
            span: TickSpan::new(Tick(0), Tick(16 * S)).expect("a span"),
            live,
        })),
        settings: PlayerSettings::default(),
        repaint: None,
    })
    .expect("a player");
    Paced { player, out, wall }
}

impl Paced {
    /// The wall clock moves on by `ds` a millisecond at a time, the device calling back as it goes.
    fn wait(&self, ds: f64) {
        let ms = (ds * 1000.0).floor();
        for _ in 0..ms as u32 {
            self.wall.step(FloatSecs::of(0.001));
            self.out.run();
        }
        self.wall.step(FloatSecs::of(ds - ms / 1000.0));
        self.out.run();
    }

    /// `press` starts play, then a frame's look at the playhead for [FRAMES] frames: each frame moves it by the frame's
    /// time within [SLEW], the first frame by exactly its time, and at the end it is the sound heard.
    fn play_and_check(&mut self, case: &str, press: impl FnOnce(&mut Player)) {
        press(&mut self.player);
        let mut last = self.player.position();
        for k in 1..=FRAMES {
            self.wait(FRAME_S);
            let t = self.player.position();
            let step = t.0 - last.0;
            let frame = (FRAME_S * S as f64) as i64;
            if k == 1 {
                assert!((step - frame).abs() <= SAMPLE, "{case}: the first frame moves by its time: {step}");
            }
            let off = (step - frame).abs();
            assert!(
                off as f64 <= frame as f64 * SLEW + SAMPLE as f64,
                "{case}: frame {k} moves {step} ticks, a frame is {frame}"
            );
            last = t;
        }
        assert!(self.player.on_sound_clock(), "{case}: on the sound");
        let heard = value_tick(self.out.hearing().expect("sound heard")).0;
        let t = self.player.position().0;
        assert!((t - heard).abs() <= SAMPLE, "{case}: the playhead {t} is the sound heard {heard}");
    }
}

#[test]
fn play_after_a_pause_moves_on_the_wall_and_joins_the_sound() {
    for (misreport_s, live) in [(0.0, false), (0.007, false), (-0.007, false), (0.007, true)] {
        let mut p = paced(pace(misreport_s), live);
        p.player.seek(Tick(2 * S));
        assert!(p.player.wait_ready(WAIT));
        p.wait(1.0);
        let play = |player: &mut Player| player.play(Speed::FORWARD);
        p.play_and_check(&format!("first play, latency {misreport_s} s off, live {live}"), play);
        p.player.pause();
        p.wait(0.5);
        p.play_and_check(&format!("play after a pause, latency {misreport_s} s off, live {live}"), play);
        let seek = |player: &mut Player| player.seek(Tick(8 * S));
        p.play_and_check(&format!("a seek while playing, latency {misreport_s} s off, live {live}"), seek);
    }
}

#[test]
fn the_sound_starts_the_device_latency_ahead_of_the_playhead() {
    let mut p = paced(pace(0.0), false);
    p.player.seek(Tick(2 * S));
    assert!(p.player.wait_ready(WAIT));
    p.wait(1.0);
    let latency = p.player.latency();
    assert!(latency > Duration::ZERO, "a device that queues sound has a latency");
    p.player.play(Speed::FORWARD);
    // the first sound heard is the playhead's: what the wall clock moved it to by then
    let from_s = p.wall.now().get();
    while p.out.hearing().is_none_or(|v| value_tick(v).0 < 2 * S) {
        p.wait(0.001);
    }
    let heard = value_tick(p.out.hearing().expect("sound heard")).0;
    let wall = 2 * S + ((p.wall.now().get() - from_s) * S as f64).round() as i64;
    assert!((heard - wall).abs() <= 1_000_000, "the first sound heard {heard} is the wall's {wall}, within a ms");
}
