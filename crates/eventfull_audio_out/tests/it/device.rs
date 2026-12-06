//! The synthetic recording's tone played into the default output device through the player: play after a pause runs
//! the clock at the wall's pace from the press, and the device's position is the clock once the sound is heard.
//! Skipped with a note on a PC without a sound output device.

use std::sync::Arc;
use std::time::{Duration, Instant};

use eventfull_audio_out::{CpalOut, OpenError, OutputPeriod, OutputSettings, PERIOD_FRAMES_DEFAULT};
use eventfull_ffmpeg::synth::{self, Recording};
use eventfull_ffmpeg::{SoundReader, VideoOptions, VideoReader};
use eventfull_picture::HwDecode;
use eventfull_player::{AudioOut, Player, PlayerInput, PlayerSettings, VideoInput};
use eventfull_time::{ClockKey, Tick};
use eventfull_view::{Speed, SystemPlayClock};
use exact_units::Millis;

const WAIT: Duration = Duration::from_secs(30);
const S: f64 = 1e9;
/// Seconds after play from which the clock is the device's position: the gap between the device's latency estimate and
/// the sound heard is closed.
const SETTLE_S: f64 = 0.5;
/// Seconds played before the pause: the device has called back long enough to know its latency.
const WARM_S: f64 = 0.6;
/// How far the smoothed position may wander from the wall's pace, in seconds: a period's jitter is less.
const WANDER_MAX_S: f64 = 0.03;

#[test]
fn the_synth_tone_plays_on_the_default_device_as_the_clock() {
    let out = match CpalOut::open_default(OutputSettings::default()) {
        Ok(out) => Arc::new(out),
        Err(e @ (OpenError::NoDevice | OpenError::Device(_))) => {
            eprintln!("skipped: no sound output device on this PC ({e})");
            return;
        }
        Err(e) => panic!("the default device opens: {e}"),
    };
    let shape = out.shape();
    assert!(shape.rate.get() >= 8_000, "a sound device's rate, not {}", shape.rate);

    let dir = tempfile::tempdir().expect("a scratch folder");
    let path = dir.path().join("recording.mp4");
    let rec = Recording {
        width: synth::WIDTH,
        height: synth::HEIGHT,
        length: Millis::new(3_000),
        fps: 30,
        gop: 30,
        cuts: vec![],
        jump: None,
        audio: true,
        b_frames: 0,
        stamp: false,
        durations: Vec::new(),
    };
    synth::write(&path, &rec).expect("a synthetic recording");
    let mut player = Player::new(PlayerInput {
        video: Some(VideoInput {
            video: VideoReader::open(&path, VideoOptions::only(HwDecode::Software)).expect("its video"),
            thumbs: None,
            index: None,
            fast: None,
        }),
        sound: Some(SoundReader::open(&path).expect("its sound")),
        out: Some(Arc::clone(&out) as Arc<dyn AudioOut>),
        wall: Arc::new(SystemPlayClock::new()),
        clock: ClockKey(1),
        extent: None,
        settings: PlayerSettings::default(),
        repaint: None,
    })
    .expect("a player");
    assert!(player.wait_ready(WAIT), "the readers caught up");
    player.play(Speed::FORWARD);
    std::thread::sleep(Duration::from_secs_f64(WARM_S));
    player.pause();
    std::thread::sleep(Duration::from_millis(300));
    let from = player.position();
    eprintln!("the device's latency after a pause: {:.4} s", player.latency().as_secs_f64());

    player.play(Speed::FORWARD);
    let started = Instant::now();
    let mut heard = Tick(0);
    let mut last = from;
    let mut first_look = true;
    // the wall's lead over the sound heard, once the device settled
    let (mut lead_min, mut lead_max) = (f64::MAX, f64::MIN);
    while started.elapsed() < Duration::from_millis(1_500) {
        player.update();
        let t = player.position();
        // read while the device's callbacks run on their own thread, some reads land inside one: the clock is the
        // device's record of the sound heard, which a callback changes at once, so no read sees half a callback
        assert!(t >= last, "the clock never goes back: {} after {}", t.0, last.0);
        last = t;
        if let Some(f) = player.sound_fault() {
            panic!("the device failed: {f}");
        }
        assert!(player.on_sound_clock(), "the device is the clock");
        heard = Tick(t.0 - from.0);
        if first_look {
            let lead = started.elapsed().as_secs_f64() - heard.0 as f64 / S;
            eprintln!("the wall's lead over the clock on the first look after play: {lead:.4} s");
            first_look = false;
        }
        let wall_s = started.elapsed().as_secs_f64();
        if wall_s > SETTLE_S {
            let lead = wall_s - heard.0 as f64 / S;
            lead_min = lead_min.min(lead);
            lead_max = lead_max.max(lead);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let wall_s = started.elapsed().as_secs_f64();
    let heard_s = heard.0 as f64 / S;
    eprintln!("heard {heard_s:.3} s in {wall_s:.3} s at {} Hz, {} channels", shape.rate, shape.channels);
    // what the device buffered before the first sample was heard: at most half a second on any sound system
    assert!(heard_s > wall_s - 0.5, "the device plays: {heard_s:.3} s heard in {wall_s:.3} s");
    assert!(heard_s <= wall_s + 0.05, "no sound is heard before it is played: {heard_s:.3} s in {wall_s:.3} s");
    eprintln!("the wall's lead over the sound: {lead_min:.4} s to {lead_max:.4} s");
    assert!(
        lead_max - lead_min < WANDER_MAX_S,
        "the position follows the wall: lead from {lead_min:.4} s to {lead_max:.4} s"
    );
    let period = check_period(&out);
    eprintln!("output period: {period:?} frames at {} Hz", shape.rate);
    player.pause();
    assert!(out.fault().is_none(), "no fault after play");
}

/// The default period, asked within the device's range, and the frames the callbacks took: the period.
fn check_period(out: &CpalOut) -> OutputPeriod {
    let period = out.period();
    assert_eq!(period.asked, PERIOD_FRAMES_DEFAULT);
    if let Some(range) = period.range {
        let within = PERIOD_FRAMES_DEFAULT.clamp(range.min, range.max);
        assert_eq!(period.set, Some(within), "the stream asks the default period within the device's range");
    }
    assert!(period.callback.is_some_and(|f| f > 0), "the callbacks took frames");
    period
}
