//! The player over FFmpeg's readers of the synthetic recording, from its file and from its packets held in memory:
//! each frame on screen carries the stamped index of the clock's frame, forward on the sound clock, backward and fast
//! on the wall; a long play on an index that grows, at flat memory.

use std::num::{NonZeroU16, NonZeroU32};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use eventfull_ffmpeg::synth::{self, Recording};
use eventfull_ffmpeg::{FrameScan, MediaSource, MemoryPackets, Pump, PumpOptions, SoundReader, VideoOptions, VideoReader};
use eventfull_picture::{FixedRate, FrameIndex, HwDecode};
use eventfull_player::{AudioOut, FakeAudioOut, Player, PlayerInput, PlayerSettings, VideoInput, fixed_rate_of};
use eventfull_sound::SoundShape;
use eventfull_time::{ClockKey, FloatSecs, Tick};
use eventfull_view::{ManualPlayClock, Speed};
use exact_units::Millis;

const WAIT: Duration = Duration::from_secs(120);
const S: i64 = 1_000_000_000;

/// Four seconds at 30 fps with the tone, written to `name` in `dir`.
fn recording(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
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
    path
}

#[test]
fn the_synthetic_recording_plays_frame_exact_against_its_sound() {
    let dir = tempfile::tempdir().expect("a scratch folder");
    let path = recording(dir.path(), "recording.mp4");
    let video = VideoReader::open(&path, VideoOptions::only(HwDecode::Software)).expect("its video");
    plays_frame_exact(video, SoundReader::open(&path).expect("its sound"));
}

#[test]
fn packets_held_in_memory_play_frame_exact_against_their_sound() {
    let dir = tempfile::tempdir().expect("a scratch folder");
    let path = recording(dir.path(), "recording.mp4");
    let packets = MemoryPackets::new();
    let mut writer = packets.writer();
    Pump::open(&path, PumpOptions::default())
        .expect("the file")
        .run(&mut [&mut writer], &mut [], &AtomicBool::new(false))
        .expect("its packets");
    packets.end();
    let source = || MediaSource::Packets(Box::new(packets.source()));
    let video = VideoReader::open_source(source(), VideoOptions::only(HwDecode::Software)).expect("its video");
    plays_frame_exact(video, SoundReader::open_source(source()).expect("its sound"));
}

/// The player over `video` and `sound` of [`recording`]: forward on the sound clock, backward, fast, a scrub, each
/// frame on screen the clock's.
fn plays_frame_exact(video: VideoReader, sound: SoundReader) {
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
        video: Some(VideoInput { video, thumbs: None, index: Some(Arc::new(index)), fast: None }),
        sound: Some(sound),
        out: Some(Arc::clone(&out) as Arc<dyn AudioOut>),
        wall: Arc::new(wall.clone()),
        clock: ClockKey(1),
        extent: None,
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
        wall.step(FloatSecs::of(1.0 / 120.0));
        out.play(400);
        check(&mut player, false);
    }
    assert!(player.on_sound_clock(), "the sound is the clock");
    assert!(player.position() > Tick(S - S / 20), "a second of sound heard, less the latency");
    assert!(out.played().iter().any(|v| v.abs() > 0.1), "the tone was played");

    player.play(Speed::REVERSE);
    for _ in 0..60 {
        wall.step(FloatSecs::of(1.0 / 120.0));
        check(&mut player, false);
    }
    player.seek(Tick(S));
    player.play(Speed::new(8).expect("a speed"));
    for _ in 0..30 {
        wall.step(FloatSecs::of(1.0 / 120.0));
        check(&mut player, true);
    }
    player.pause();
    player.scrub(Tick(2 * S + S / 3));
    // the exact frame decodes once the playhead stood still for the scrub's settle
    wall.step(FloatSecs::of(f64::from(PlayerSettings::default().scrub_settle.get()) / 1000.0));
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
        video: Some(VideoInput {
            video,
            thumbs: None,
            index: Some(Arc::clone(&index) as Arc<dyn FrameIndex>),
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
        wall.step(FloatSecs::of(1.0 / 120.0));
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

/// The process's anonymous resident memory in bytes, from `/proc/self/status`.
fn anon_bytes() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").expect("the process's status");
    let line = status.lines().find(|l| l.starts_with("RssAnon:")).expect("an RssAnon line");
    let kb: u64 = line.split_whitespace().nth(1).and_then(|v| v.parse().ok()).expect("a size in kB");
    kb * 1024
}

#[test]
fn a_long_play_on_a_growing_scan_shows_every_frame_at_flat_memory() {
    /// Seconds played, of the recording's minute.
    const PLAY_S: usize = 50;
    /// Steps of the clock a second.
    const STEPS: usize = 120;
    /// Packets the scan reads every tenth of a second: about 30 frames, three times what plays meanwhile.
    const SCAN_PACKETS: usize = 64;
    /// Growth of anonymous memory from the first second of the play to its end, in bytes.
    const GROWTH_BYTES_MAX: u64 = 4 << 20;
    /// Stamps a frame can carry: ten bits, so the stamp counts frames modulo this.
    const STAMPS: u64 = 1 << 10;

    let dir = tempfile::tempdir().expect("a scratch folder");
    let path = dir.path().join("recording.mp4");
    let rec = Recording {
        width: synth::WIDTH,
        height: synth::HEIGHT,
        length: Millis::new(60_000),
        fps: 30,
        gop: 30,
        cuts: vec![Millis::new(20_000)],
        jump: None,
        audio: true,
        b_frames: 2,
        stamp: true,
        durations: Vec::new(),
    };
    synth::write(&path, &rec).expect("a synthetic recording");
    // the scan the player starts on: its first packets, then on in steps while the picture plays
    let mut scan = FrameScan::open(&path).expect("a scan");
    let index = scan.index();
    while index.len() == 0 {
        assert!(!scan.read_on(SCAN_PACKETS).expect("a step").at_end, "frames before the file's end");
    }
    let shape = SoundShape {
        rate: NonZeroU32::new(48_000).expect("not 0"),
        channels: NonZeroU16::new(2).expect("not 0"),
    };
    let out = Arc::new(FakeAudioOut::new(shape, 480, WAIT));
    let wall = ManualPlayClock::new();
    let mut player = Player::new(PlayerInput {
        video: Some(VideoInput {
            video: VideoReader::open(&path, VideoOptions::only(HwDecode::Software)).expect("its video"),
            thumbs: None,
            index: Some(Arc::clone(&index) as Arc<dyn FrameIndex>),
            fast: None,
        }),
        sound: Some(SoundReader::open(&path).expect("its sound")),
        out: Some(Arc::clone(&out) as Arc<dyn AudioOut>),
        wall: Arc::new(wall.clone()),
        clock: ClockKey(1),
        extent: None,
        settings: PlayerSettings::default(),
        repaint: None,
    })
    .expect("a player");

    player.play(Speed::FORWARD);
    let mut before = None;
    for step in 0..PLAY_S * STEPS {
        if step % (STEPS / 10) == 0 {
            scan.read_on(SCAN_PACKETS).expect("a step");
        }
        wall.step(FloatSecs::of(1.0 / STEPS as f64));
        out.play(48_000 / STEPS);
        out.clear_played();
        assert!(player.wait_ready(WAIT), "the reader caught up");
        let t = player.position();
        let shown = player.on_screen().expect("a frame on screen").clone();
        let luma = &shown.picture.planes()[0];
        let stamp = u64::from(synth::stamp(&luma.data, luma.stride as usize));
        assert_eq!(stamp, shown.ordinal % STAMPS, "the picture is the frame its ordinal names");
        let want = index.ordinal_at(t).expect("inside");
        assert!(shown.ordinal.abs_diff(want) <= 1, "frame {} at the clock's {want}, {step} steps in", shown.ordinal);
        if step == STEPS {
            before = Some(anon_bytes());
        }
    }
    assert_eq!(player.speed(), Some(Speed::FORWARD), "still playing");
    assert!(
        player.position() > Tick(i64::try_from(PLAY_S - 1).expect("small") * S),
        "the clock ran the whole play"
    );
    let grown = anon_bytes().saturating_sub(before.expect("a second played"));
    assert!(grown < GROWTH_BYTES_MAX, "anonymous memory grew {grown} bytes over the play");
}
