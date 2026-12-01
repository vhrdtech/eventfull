//! The player over FFmpeg's readers of the synthetic recording: each frame on screen carries the stamped index of the
//! clock's frame, forward on the sound clock, backward and fast on the wall.

use std::num::{NonZeroU16, NonZeroU32};
use std::sync::Arc;
use std::time::Duration;

use eventfull_ffmpeg::synth::{self, Recording};
use eventfull_ffmpeg::{SoundReader, VideoOptions, VideoReader};
use eventfull_picture::{FixedRate, FrameIndex, HwDecode};
use eventfull_player::{AudioOut, FakeAudioOut, Player, PlayerInput, PlayerSettings, fixed_rate_of};
use eventfull_sound::SoundShape;
use eventfull_time::{ClockKey, Tick};
use eventfull_view::{ManualPlayClock, Speed};
use exact_units::Millis;

const WAIT: Duration = Duration::from_secs(120);
const S: i64 = 1_000_000_000;

#[test]
fn the_synthetic_recording_plays_frame_exact_against_its_sound() {
    let dir = tempfile::tempdir().expect("a scratch folder");
    let path = dir.path().join("recording.mp4");
    let rec = Recording {
        width: synth::WIDTH,
        height: synth::HEIGHT,
        length: Millis::new(4_000),
        fps: 30,
        gop: 30,
        cuts: vec![Millis::new(1_500)],
        jump: None,
        audio: true,
        b_frames: 2,
        stamp: true,
        durations: Vec::new(),
    };
    synth::write(&path, &rec).expect("a synthetic recording");
    let video = VideoReader::open(&path, VideoOptions::only(HwDecode::Software)).expect("its video");
    let index = FixedRate {
        keyframe_every: 30,
        ..fixed_rate_of(video.info()).expect("a rate and a length")
    };
    let shape = SoundShape {
        rate: NonZeroU32::new(48_000).expect("not 0"),
        channels: NonZeroU16::new(2).expect("not 0"),
    };
    let out = Arc::new(FakeAudioOut::new(shape, 480, WAIT));
    let wall = ManualPlayClock::new();
    let mut player = Player::new(PlayerInput {
        video,
        thumbs: None,
        sound: Some(SoundReader::open(&path).expect("its sound")),
        out: Some(Arc::clone(&out) as Arc<dyn AudioOut>),
        wall: Arc::new(wall.clone()),
        clock: ClockKey(1),
        index: Some(Arc::new(index)),
        settings: PlayerSettings::default(),
        repaint: None,
    })
    .expect("a player");

    let check = |player: &mut Player, keyframes: bool| {
        assert!(player.wait_ready(WAIT), "the reader caught up");
        let t = player.position();
        let shown = player.on_screen().expect("a frame on screen").clone();
        let luma = &shown.picture.planes()[0];
        let stamp = u64::from(synth::stamp(&luma.data, luma.stride as usize));
        assert_eq!(stamp, shown.ordinal, "the picture is the frame its ordinal names");
        let want = index.ordinal_at(t).expect("inside");
        let near = if keyframes { 30 } else { 1 };
        assert!(shown.ordinal.abs_diff(want) <= near, "frame {} at the clock's {want}", shown.ordinal);
    };

    check(&mut player, false);
    player.play(Speed::FORWARD);
    for _ in 0..120 {
        wall.step(1.0 / 120.0);
        out.play(400);
        check(&mut player, false);
    }
    assert!(player.on_sound_clock(), "the sound is the clock");
    assert!(player.position() > Tick(S - S / 20), "a second of sound heard, less the latency");
    assert!(out.played().iter().any(|v| v.abs() > 0.1), "the tone was played");

    player.play(Speed::REVERSE);
    for _ in 0..60 {
        wall.step(1.0 / 120.0);
        check(&mut player, false);
    }
    player.seek(Tick(S));
    player.play(Speed::new(8).expect("a rung"));
    for _ in 0..30 {
        wall.step(1.0 / 120.0);
        check(&mut player, true);
    }
    player.pause();
    player.scrub(Tick(2 * S + S / 3));
    check(&mut player, false);
    assert_eq!(player.on_screen().map(|f| f.ordinal), Some(70));
}

#[test]
fn a_variable_rate_recording_plays_frame_exact_on_its_scanned_index() {
    let dir = tempfile::tempdir().expect("a scratch folder");
    let path = dir.path().join("recording.mkv");
    let rec = Recording {
        width: synth::WIDTH,
        height: synth::HEIGHT,
        length: Millis::new(3_000),
        fps: 60,
        gop: 12,
        cuts: Vec::new(),
        jump: None,
        audio: false,
        b_frames: 2,
        stamp: true,
        durations: vec![1, 2, 3, 1],
    };
    synth::write(&path, &rec).expect("a synthetic recording");
    let video = VideoReader::open(&path, VideoOptions::only(HwDecode::Software)).expect("its video");
    let index = eventfull_ffmpeg::scan(&path).expect("a scan");
    let wall = ManualPlayClock::new();
    let mut player = Player::new(PlayerInput::<_, SoundReader> {
        video,
        thumbs: None,
        sound: None,
        out: None,
        wall: Arc::new(wall.clone()),
        clock: ClockKey(1),
        index: Some(Arc::clone(&index) as Arc<dyn FrameIndex>),
        settings: PlayerSettings::default(),
        repaint: None,
    })
    .expect("a player");
    let last = index.frame(index.len() - 1).expect("frames");
    assert_eq!(player.extent().end(), last.span.end(), "the player covers the scanned frames");

    let check = |player: &mut Player| {
        assert!(player.wait_ready(WAIT), "the reader caught up");
        let t = player.position();
        let shown = player.on_screen().expect("a frame on screen").clone();
        let luma = &shown.picture.planes()[0];
        let stamp = u64::from(synth::stamp(&luma.data, luma.stride as usize));
        assert_eq!(stamp, shown.ordinal, "the picture is the frame its ordinal names");
        let want = index.ordinal_at(t).expect("inside");
        assert!(shown.ordinal.abs_diff(want) <= 1, "frame {} at the clock's {want}", shown.ordinal);
    };
    check(&mut player);
    player.play(Speed::FORWARD);
    for _ in 0..90 {
        wall.step(1.0 / 120.0);
        check(&mut player);
    }
    // frames 3 to 6 last 1, 1, 2 and 3 sixtieths of a second (MKV keeps milliseconds): a seek into each shows it
    player.pause();
    for ordinal in 3..=6 {
        let span = index.frame(ordinal).expect("inside").span;
        let sixtieths = [1, 1, 2, 3][ordinal as usize - 3];
        let lasts = span.end().0 - span.start().0;
        assert!(lasts.abs_diff(sixtieths * S / 60) < 1_000_000, "frame {ordinal} lasts {lasts} ns");
        player.seek(Tick(span.end().0 - 1));
        check(&mut player);
        assert_eq!(player.on_screen().map(|f| f.ordinal), Some(ordinal), "the frame on screen at its span's last tick");
    }
}
