//! A stream that comes in segments, played a set time behind its live edge out of a store in memory: real H.264 and AAC in
//! transport streams, decoded in software (and on VA-API where this PC has it), a fake sound device as the clock.

use std::io::Cursor;
use std::num::{NonZeroU16, NonZeroU32};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use eventfull_core::{ProducerOwned, RunRecordOwned};
use eventfull_ffmpeg::synth::{self, Recording, WriteOptions};
use eventfull_ffmpeg::{MediaSource, SoundReader, VideoOptions, VideoReader};
use eventfull_packets::{LiveOptions, LiveReader, LiveTape};
use eventfull_picture::{FrameIndex, HwDecode};
use eventfull_player::{AudioOut, Extent, ExtentSource, FakeAudioOut, Player, PlayerInput, PlayerSettings, VideoInput};
use eventfull_sound::SoundShape;
use eventfull_store::Missed;
use eventfull_time::{ClockKey, FloatSecs, Tick, Ticks};
use eventfull_view::{ManualPlayClock, Speed};
use exact_units::{Bytes, Millis};
use ww_version::{FullVersionOwned, VersionOwned};

const S: i64 = 1_000_000_000;
/// Against a hang only: every wait ends on a condition long before.
const WAIT: Duration = Duration::from_secs(20);
/// Steps of the clock and the device a second.
const STEPS: usize = 100;
/// What play waits for after it ran dry.
const REFILL: Millis<u32> = Millis::new(3_000);

/// How the stream's segments are made.
#[derive(Debug, Clone, Copy)]
struct Shape {
    size: [u32; 2],
    fps: i32,
    /// Seconds of a segment, a keyframe at each second.
    secs: i64,
}

const SMALL: Shape = Shape { size: [synth::WIDTH, synth::HEIGHT], fps: 25, secs: 2 };

impl Shape {
    fn frames(self) -> u64 {
        u64::from(self.fps.unsigned_abs()) * self.secs.unsigned_abs()
    }

    /// A segment of a transport stream whose clock is at `start` milliseconds.
    fn segment(self, start: i64) -> Vec<u8> {
        let dir = tempfile::tempdir().expect("a scratch folder");
        let path = dir.path().join("segment.ts");
        let rec = Recording {
            width: self.size[0],
            height: self.size[1],
            length: Millis::new(self.secs * 1000),
            fps: self.fps,
            gop: self.fps.unsigned_abs(),
            cuts: Vec::new(),
            jump: None,
            audio: true,
            b_frames: 2,
            stamp: true,
            durations: Vec::new(),
        };
        synth::write_with(&path, &rec, WriteOptions { start: Millis::new(start), ..WriteOptions::default() }).expect("a segment");
        std::fs::read(&path).expect("its bytes")
    }
}

fn record() -> RunRecordOwned {
    RunRecordOwned {
        producer: ProducerOwned {
            id: "live".into(),
            version: FullVersionOwned::new("live".into(), VersionOwned::new(0, 1, 0)),
            git_sha: "0".into(),
        },
        settings: None,
        inputs: vec![],
        covers: None,
        application: None,
        aliases: Vec::new(),
        covers_parts: Vec::new(),
    }
}

/// A stream under way: what came of it so far, and the clock of its next segment.
struct Station {
    tape: LiveTape,
    shape: Shape,
    /// The clock of the next segment, milliseconds.
    next: i64,
}

impl Station {
    fn new(shape: Shape, options: LiveOptions) -> Self {
        let tape = LiveTape::new(&record(), ClockKey(1), options).expect("a tape");
        Self { tape, shape, next: 100_000 }
    }

    /// The next segment comes.
    fn come(&mut self) {
        let bytes = self.shape.segment(self.next);
        self.next += self.shape.secs * 1000;
        self.push(bytes);
    }

    fn push(&mut self, bytes: Vec<u8>) {
        let source = MediaSource::Stream(Box::new(Cursor::new(bytes)));
        self.tape.segment(source, None, &AtomicBool::new(false)).expect("a segment");
    }

    fn end(&self) -> Tick {
        self.tape.reader().reach().expect("held").span.end()
    }
}

/// The live reader as a player's extent.
struct Reach(LiveReader);

impl ExtentSource for Reach {
    fn extent(&self) -> Extent {
        let r = self.0.reach().expect("a player is made once something is held");
        Extent { span: r.span, live: r.live }
    }
}

struct Rig {
    player: Player,
    out: Arc<FakeAudioOut>,
    wall: ManualPlayClock,
    index: Arc<dyn FrameIndex>,
    frames: u64,
}

fn rig(station: &Station) -> Rig {
    rig_on(station, HwDecode::Software, PlayerSettings { live_refill: REFILL, ..PlayerSettings::default() })
}

fn rig_on(station: &Station, device: HwDecode, settings: PlayerSettings) -> Rig {
    let reader = station.tape.reader();
    let shape = SoundShape {
        rate: NonZeroU32::new(48_000).expect("not 0"),
        channels: NonZeroU16::new(2).expect("not 0"),
    };
    let out = Arc::new(FakeAudioOut::new(shape, 480, WAIT));
    let wall = ManualPlayClock::new();
    let index = reader.frames();
    let video = reader.video().expect("read").expect("video");
    let sound = reader.sound().expect("read").expect("sound");
    let player = Player::new(PlayerInput {
        video: Some(VideoInput {
            video: VideoReader::open_source(video, VideoOptions::only(device)).expect("its video"),
            thumbs: None,
            index: Some(Arc::clone(&index)),
            fast: None,
        }),
        sound: Some(SoundReader::open_source(sound).expect("its sound")),
        out: Some(Arc::clone(&out) as Arc<dyn AudioOut>),
        wall: Arc::new(wall.clone()),
        clock: ClockKey(1),
        extent: Some(Arc::new(Reach(reader))),
        settings,
        repaint: None,
    })
    .expect("a player");
    Rig { player, out, wall, index, frames: station.shape.frames() }
}

impl Rig {
    /// A hundredth of a second: the wall clock moves, the device takes what it plays, the player looks at both.
    fn step(&mut self) {
        self.wall.step(FloatSecs::of(1.0 / STEPS as f64));
        self.out.play(48_000 / STEPS);
        self.player.update();
    }

    /// Play of `secs` seconds, the picture on screen the clock's at each step, sound at each.
    fn plays(&mut self, secs: usize, what: &str) {
        self.goes();
        let from = self.player.position();
        for k in 0..secs * STEPS {
            self.step();
            self.assert_in_step(what);
            if k > 5 {
                assert!(self.is_heard(), "{what}: silence {k} steps in");
            }
            self.out.clear_played();
        }
        let played = self.player.position().0 - from.0;
        let want = i64::try_from(secs).expect("small") * S;
        assert!((played - want).abs() < S / 20, "{what}: {played} ns played in {secs} s");
    }

    /// Waits until play that stands for its readers goes on.
    fn goes(&mut self) {
        let since = Instant::now();
        let from = self.player.position();
        while self.player.position() == from {
            self.step();
            assert!(since.elapsed() < WAIT, "play stands at {from:?}");
        }
        self.out.clear_played();
    }

    fn is_heard(&self) -> bool {
        self.out.played().iter().any(|v| v.abs() > 1e-3)
    }

    /// The picture on screen is the frame at the playhead, and carries that frame's number in its segment.
    fn assert_in_step(&mut self, what: &str) {
        assert!(self.player.wait_ready(WAIT), "{what}: the reader caught up");
        let t = self.player.position();
        let shown = self.player.on_screen().expect("a frame on screen").clone();
        let want = self.index.ordinal_at(t).expect("held");
        assert!(shown.ordinal.abs_diff(want) <= 1, "{what}: frame {} at the clock's {want}", shown.ordinal);
        assert_eq!(self.stamp(), shown.ordinal % self.frames, "{what}: the picture is the frame its ordinal names");
    }

    /// The number the picture on screen carries.
    fn stamp(&self) -> u64 {
        let shown = self.player.on_screen().expect("a frame on screen");
        let luma = &shown.picture.planes()[0];
        // a stamp counts to 1023, more than a segment's frames
        u64::from(synth::stamp(&luma.data, luma.stride as usize))
    }

    /// Steps until play stands for more to come.
    fn runs_dry(&mut self) {
        let left = usize::try_from(self.player.behind().0 / S).expect("ahead") + 2;
        for _ in 0..left * STEPS {
            if self.player.waiting().is_some() {
                return;
            }
            self.step();
        }
        panic!("play did not stand at the live edge: {:?}", self.player.behind());
    }
}

fn is_near(a: Ticks, secs: i64) -> bool {
    (a.0 - secs * S).abs() < S / 5
}

/// 1080p50 with its sound, 45 s behind, decoded on `device`: segments come while it plays.
fn full_size_plays_behind(device: HwDecode) {
    const FULL: Shape = Shape { size: [1920, 1080], fps: 50, secs: 2 };
    let mut station = Station::new(FULL, LiveOptions::default());
    // one segment sent over and over: its clock starts anew each time, which the tape joins
    let bytes = FULL.segment(100_000);
    for _ in 0..25 {
        station.push(bytes.clone());
    }
    let mut r = rig_on(&station, device, PlayerSettings { live_refill: REFILL, ..PlayerSettings::default() });
    r.player.go_live(Ticks(45 * S));
    assert!(is_near(r.player.behind(), 45), "{:?}", r.player.behind());
    for _ in 0..2 {
        r.plays(2, "1080p50");
        station.push(bytes.clone());
    }
    assert!(is_near(r.player.behind(), 45), "{:?}", r.player.behind());
    assert!(r.player.on_sound_clock(), "the sound is the clock");
    assert!(r.player.reader_fault().is_none(), "{:?}", r.player.reader_fault());
}

#[test]
fn full_size_plays_45_seconds_behind_the_live_edge() {
    full_size_plays_behind(HwDecode::Software);
}

#[test]
fn full_size_plays_on_vaapi() {
    if !eventfull_ffmpeg::devices().contains(&HwDecode::Vaapi) {
        eprintln!("skipped: no VA-API decoder on this PC");
        return;
    }
    full_size_plays_behind(HwDecode::Vaapi);
}

#[test]
fn a_gap_in_arrival_plays_out_stalls_and_goes_on_by_itself_in_sync() {
    let mut station = Station::new(SMALL, LiveOptions::default());
    for _ in 0..3 {
        station.come();
    }
    let mut r = rig(&station);
    r.player.go_live(Ticks(4 * S));
    r.plays(1, "before the gap");
    // nothing comes: what is held plays out, then play stands, silent, still playing
    r.runs_dry();
    let edge = r.player.position();
    assert!(station.end().0 - edge.0 <= 1, "{edge:?} of {:?}", station.end());
    assert_eq!((r.player.speed(), r.player.waiting()), (Some(Speed::FORWARD), Some(Missed::NotHere)));
    for _ in 0..STEPS {
        r.step();
    }
    r.out.clear_played();
    r.step();
    assert!(!r.is_heard(), "silence while it stands");
    assert_eq!(r.player.position(), edge, "it stands");
    // two seconds are less than the refill
    station.come();
    r.step();
    assert_eq!((r.player.position(), r.player.waiting()), (edge, Some(Missed::NotHere)));
    station.come();
    r.goes();
    assert_eq!(r.player.waiting(), None);
    r.plays(2, "after the gap");
    assert!(r.player.on_sound_clock(), "the sound is the clock again");
}

/// Without a refill play goes on with whatever comes, its sound too.
#[test]
fn play_at_the_edge_goes_on_with_each_segment() {
    let mut station = Station::new(SMALL, LiveOptions::default());
    station.come();
    let mut r = rig_on(&station, HwDecode::Software, PlayerSettings::default());
    r.player.go_live(Ticks(S));
    for n in 0..3 {
        for _ in 0..3 * STEPS {
            r.step();
        }
        let edge = station.end();
        // the device keeps its last 10 ms
        assert!(edge.0 - r.player.position().0 <= S / 90, "segment {n}: it stands at the edge");
        station.come();
        r.player.update();
        r.out.clear_played();
        r.assert_in_step("at the edge");
        for _ in 0..STEPS {
            r.step();
        }
        assert!(r.is_heard(), "segment {n}: the sound goes on");
        r.assert_in_step("past the edge");
        assert!(r.player.on_sound_clock(), "segment {n}: on the sound's clock");
    }
}

#[test]
fn a_jump_of_the_streams_clock_and_a_wrap_play_through() {
    /// After how many milliseconds a transport stream's timestamps wrap; the muxer puts them 1.4 s on.
    const WRAP: i64 = (1 << 33) / 90 - 1_400;
    for (what, starts) in [
        ("a jump", [100_000, 102_000, 7_000, 9_000]),
        ("a wrap", [WRAP - 4_000, WRAP - 2_000, WRAP, WRAP + 2_000]),
        ("a wrap inside a segment", [WRAP - 3_000, WRAP - 1_000, WRAP + 1_000, WRAP + 3_000]),
    ] {
        let mut station = Station::new(SMALL, LiveOptions::default());
        for start in starts {
            station.push(SMALL.segment(start));
        }
        let mut r = rig(&station);
        r.player.go_live(Ticks(6 * S));
        r.plays(5, what);
    }
}

/// A stream kept for its last 6 s, in pieces small enough that each segment drops one.
fn short_tape() -> Station {
    Station::new(
        SMALL,
        LiveOptions {
            kept: Ticks(6 * S),
            bytes_max: Bytes::new(8 << 20),
            ..LiveOptions::default()
        },
    )
}

/// Segments come until the first tick held is past `t`.
fn come_past(station: &mut Station, t: Tick) {
    let segment = SMALL.segment(100_000);
    for _ in 0..1_000 {
        if station.tape.reader().reach().expect("held").span.start() > t {
            return;
        }
        station.push(segment.clone());
    }
    panic!("nothing was dropped");
}

#[test]
fn a_part_dropped_under_a_paused_playhead_is_told_and_play_goes_on() {
    let mut station = short_tape();
    for _ in 0..3 {
        station.come();
    }
    let mut r = rig(&station);
    r.player.go_live(Ticks(4 * S));
    r.plays(1, "before the pause");
    r.player.pause();
    let paused = r.player.position();
    let (picture, stamp) = (r.player.on_screen().expect("a picture").ordinal, r.stamp());
    assert_eq!(r.player.lost(), None);

    come_past(&mut station, paused);
    r.step();
    let front = |s: &Station| s.tape.reader().reach().expect("held").span.start();
    let first = front(&station);
    assert_eq!(r.player.position(), first, "the playhead goes with the first tick held");
    assert_eq!(r.player.lost().map(|l| (l.start(), l.end())), Some((paused, first)));
    assert_eq!(r.player.on_screen().map(|f| f.ordinal), Some(picture), "its picture stays");
    assert_eq!(r.stamp(), stamp);
    assert_eq!(r.player.speed(), None, "still paused");
    come_past(&mut station, first);
    r.step();
    assert_eq!(r.player.lost().map(|l| (l.start(), l.end())), Some((paused, front(&station))), "all of it is told");

    r.player.play(Speed::FORWARD);
    let on = r.player.position();
    assert!(on > front(&station), "play goes on past the first tick held");
    assert_eq!(r.player.lost().map(|l| (l.start(), l.end())), Some((paused, on)));
    r.plays(1, "after the drop");
    r.player.seek(on);
    assert_eq!(r.player.lost(), None, "a seek is a new start");
}

#[test]
fn play_the_drop_overtakes_goes_on_with_what_is_held() {
    let mut station = short_tape();
    for _ in 0..3 {
        station.come();
    }
    let mut r = rig(&station);
    r.player.go_live(Ticks(4 * S));
    r.plays(1, "before the drop");
    let at = r.player.position();
    come_past(&mut station, at);
    r.step();
    assert_eq!(r.player.lost().map(|l| l.start()).is_some_and(|l| l >= at), true, "{:?}", r.player.lost());
    assert_eq!(r.player.speed(), Some(Speed::FORWARD), "still playing");
    r.plays(1, "after the drop");
}

#[test]
fn pause_and_seek_stay_within_what_is_held() {
    let mut station = Station::new(SMALL, LiveOptions::default());
    for _ in 0..5 {
        station.come();
    }
    let mut r = rig(&station);
    let span = r.player.extent();
    r.player.go_live(Ticks(3 * S));
    r.plays(1, "live");
    r.player.pause();
    let t = r.player.position();
    for _ in 0..STEPS {
        r.step();
    }
    assert_eq!(r.player.position(), t, "paused");
    station.come();
    r.step();
    assert_eq!(r.player.position(), t, "paused while more comes");
    r.player.play(Speed::FORWARD);
    r.plays(1, "played on");
    for to in [Tick(4 * S + 123), Tick(S), span.start(), Tick(-5 * S)] {
        r.player.seek(to);
        r.assert_in_step("sought while playing");
        r.plays(1, "after a seek back");
        r.player.pause();
        r.player.seek(to);
        r.assert_in_step("sought while paused");
        assert_eq!(r.player.position(), to.max(span.start()));
        r.player.play(Speed::FORWARD);
    }
    r.player.seek(Tick(i64::MAX));
    assert!(r.player.behind().0 <= 1, "the last tick held");
}
