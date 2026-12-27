//! The player over files of another PC (TL-379), through the real remote files and a link in memory: it plays what is here,
//! stands and says what it waits for where bytes are missing, and goes on by itself with picture and sound together. A
//! seek, a pause and a drop never wait.
//!
//! The media are the generated ones of [crate::fakes], each frame and sample there only once a byte of its second was read
//! from the file of the other PC.

use std::num::{NonZeroU16, NonZeroU32};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use eventfull_picture::{FixedRate, FrameShape, Step, VideoFrame, VideoInfo, VideoRead};
use eventfull_player::{AudioOut, FakeAudioOut, Player, PlayerInput, PlayerSettings, VideoInput};
use eventfull_remote_store::{Bell, FakeHome, LONG, RemoteStoreFiles};
use eventfull_sound::{AudioInfo, SoundRead, SoundShape, SoundStream};
use eventfull_store::{FileSystem, Missed, StoreFile, StoreFiles};
use eventfull_time::{ClockKey, FloatSecs, Tick, TickSpan};
use eventfull_view::{ManualPlayClock, PlaySource, Speed};

use crate::fakes::{Log, RATE, Refused, Sound, Stream, Video, ordinal_of, value_tick};
use crate::play::view_of_media;

const S: i64 = 1_000_000_000;
/// Seconds of media, each in a block of its own.
const SECONDS: u64 = 10;
/// The bytes that come in one request, a block of the cache.
const BLOCK: u64 = 256 << 10;
/// The seconds of media here before the gate shuts.
const HERE: u64 = 3;
const FRAMES: u64 = SECONDS * 30;
const STEP_S: f64 = 1.0 / 120.0;
const STEP_SAMPLES: usize = 400;
/// Samples the device holds between taking and playing them.
const LATENCY: u64 = 960;
/// The file of the media on the other PC.
const MEDIA: &str = "media";

/// Why the media of the other PC gave nothing.
#[derive(Debug)]
enum FarError {
    /// The generated media refused.
    Media(Refused),
    /// The file's bytes did not come.
    File(Box<dyn std::error::Error + Send + Sync>),
}

impl std::fmt::Display for FarError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Media(_) => f.write_str("the generated media refused"),
            Self::File(_) => f.write_str("the file of the media gave nothing"),
        }
    }
}

impl std::error::Error for FarError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Media(e) => Some(e),
            Self::File(e) => Some(&**e),
        }
    }
}

impl From<Refused> for FarError {
    fn from(e: Refused) -> Self {
        Self::Media(e)
    }
}

/// Reads the byte that stands for the media at `t`.
fn reach(file: &dyn StoreFile, t: Tick) -> Result<(), FarError> {
    let second = u64::try_from(t.0 / S).expect("the media start at tick 0").min(SECONDS - 1);
    file.read_at(second * BLOCK, &mut [0]).map_err(|e| FarError::File(Box::new(e)))
}

/// [Video] whose frames are read from the other PC.
struct FarVideo {
    video: Video,
    file: Box<dyn StoreFile>,
}

struct FarFrames<'r> {
    frames: std::vec::IntoIter<Result<VideoFrame, Refused>>,
    file: &'r dyn StoreFile,
}

impl Iterator for FarFrames<'_> {
    type Item = Result<VideoFrame, FarError>;

    fn next(&mut self) -> Option<Self::Item> {
        let frame = self.frames.next()?;
        Some(frame.map_err(FarError::from).and_then(|f| reach(self.file, f.start).map(|()| f)))
    }
}

impl VideoRead for FarVideo {
    type Error = FarError;
    type Frames<'r> = FarFrames<'r>;

    fn info(&self) -> &VideoInfo {
        self.video.info()
    }

    fn frames(&mut self, span: TickSpan, shape: FrameShape, step: Step) -> Result<FarFrames<'_>, FarError> {
        let frames = self.video.frames(span, shape, step)?;
        Ok(FarFrames { frames, file: &*self.file })
    }
}

/// [Sound] whose samples are read from the other PC.
struct FarSound {
    sound: Sound,
    file: Box<dyn StoreFile>,
}

struct FarStream<'r> {
    stream: Stream,
    /// Samples read so far.
    read: i64,
    file: &'r dyn StoreFile,
}

impl SoundStream for FarStream<'_> {
    type Error = FarError;

    fn shape(&self) -> SoundShape {
        self.stream.shape()
    }

    fn start(&self) -> Tick {
        self.stream.start()
    }

    fn read(&mut self, out: &mut [f32]) -> Result<usize, FarError> {
        let last = self.read + i64::try_from(out.len()).expect("a small buffer") - 1;
        for k in [self.read, last] {
            reach(self.file, self.shape().tick_of(self.start(), k).ok_or(Refused)?)?;
        }
        let n = self.stream.read(out)?;
        self.read += i64::try_from(n).expect("a small buffer");
        Ok(n)
    }
}

impl SoundRead for FarSound {
    type Error = FarError;
    type Stream<'r> = FarStream<'r>;

    fn info(&self) -> &AudioInfo {
        self.sound.info()
    }

    fn sound(&mut self, span: TickSpan, shape: SoundShape) -> Result<FarStream<'_>, FarError> {
        let stream = self.sound.sound(span, shape)?;
        Ok(FarStream { stream, read: 0, file: &*self.file })
    }
}

struct Rig {
    player: Player,
    out: Arc<FakeAudioOut>,
    wall: ManualPlayClock,
    index: FixedRate,
}

/// The player over the media in the file at `path` of `files`, its first frame on screen.
fn rig(files: &Arc<dyn StoreFiles>, path: &Path) -> Rig {
    let log = Log::default();
    let open = || files.open(path).expect("the file of the media");
    let video = Video::new(FRAMES, &log);
    let index = video.index;
    let length = video.info.length.expect("a length");
    let shape = SoundShape {
        rate: NonZeroU32::new(RATE).expect("not 0"),
        channels: NonZeroU16::new(1).expect("not 0"),
    };
    let out = Arc::new(FakeAudioOut::new(shape, LATENCY, LONG));
    let wall = ManualPlayClock::new();
    let input = PlayerInput {
        video: Some(VideoInput {
            video: FarVideo { video, file: open() },
            thumbs: None,
            index: Some(Arc::new(index)),
            fast: None,
        }),
        sound: Some(FarSound { sound: Sound::new(length, &log), file: open() }),
        out: Some(Arc::clone(&out) as Arc<dyn AudioOut>),
        wall: Arc::new(wall.clone()),
        clock: ClockKey(1),
        extent: None,
        settings: PlayerSettings::default(),
        repaint: None,
    };
    let mut player = Player::over(input, files).expect("a player");
    assert!(player.wait_ready(LONG), "the first frame");
    Rig { player, out, wall, index }
}

/// The other PC with the media's file, and what tells of its news.
struct Far {
    home: FakeHome,
    files: Arc<RemoteStoreFiles>,
    bell: Bell,
    /// The other PC's folder and the block cache.
    _scratch: tempfile::TempDir,
}

impl Far {
    /// Takes the link down or brings it back, and waits until the files know.
    fn set_down(&self, down: bool) {
        self.home.set_down(down);
        self.bell.until(|| (self.files.link_error().is_some() == down).then_some(()));
    }
}

/// The media on another PC, their first [HERE] seconds here and nothing more given for now.
fn far() -> (Far, Rig) {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let folder = scratch.path().join("home");
    std::fs::create_dir(&folder).expect("the other PC's folder");
    write_media(&folder.join(MEDIA));
    let home = FakeHome::of(&folder).expect("the folder reads");
    let files = home.files(&scratch.path().join("cache"), Path::new("/other-pc"), LONG);
    let bell = Bell::of(&files);
    let path = Path::new("/other-pc").join(MEDIA);
    let file = files.open(&path).expect("the file of the media");
    for second in 0..HERE {
        file.read_at(second * BLOCK, &mut [0]).expect("the other PC gives it");
    }
    home.shut();
    let given = home.given();
    assert!(
        given.iter().all(|(_, range)| range.end <= HERE * BLOCK),
        "only the first seconds are here: {given:?}"
    );
    let shared: Arc<dyn StoreFiles> = files.clone();
    let rig = rig(&shared, &path);
    (Far { home, files, bell, _scratch: scratch }, rig)
}

fn write_media(path: &Path) {
    let len = usize::try_from(SECONDS * BLOCK).expect("small");
    std::fs::write(path, vec![0; len]).expect("written");
}

impl Rig {
    /// A frame of the host: the wall moves, the device takes what is there, the player catches up.
    fn step(&mut self) {
        self.wall.step(FloatSecs::of(STEP_S));
        self.out.play_what_is_there(STEP_SAMPLES);
        self.player.update();
    }

    /// Frames of the host until `done` holds, however long the readers take.
    fn until(&mut self, done: impl Fn(&Self) -> bool) {
        while !done(self) {
            self.step();
            std::thread::yield_now();
        }
    }

    fn at_s(&mut self) -> f64 {
        self.player.position().0 as f64 / S as f64
    }

    fn plays_past(&mut self, s: f64) {
        while self.at_s() <= s {
            self.step();
            std::thread::yield_now();
        }
    }

    /// The tick of the sample heard now, where the device's last buffers hold sound without a break.
    fn heard(&self) -> Option<Tick> {
        let played = self.out.played();
        let tail = played.get(played.len().checked_sub(LATENCY as usize)?..)?;
        let (first, last) = (value_tick(*tail.first()?), value_tick(*tail.last()?));
        let even = (i64::try_from(LATENCY).ok()? - 1) * S / i64::from(RATE);
        (first.0 > 0 && (last.0 - first.0 - even).abs() <= 2_000).then_some(first)
    }

    /// The picture on screen and the sound heard are both the playhead's.
    fn check_together(&mut self) {
        while !(self.player.on_sound_clock() && self.heard().is_some()) {
            self.step();
            std::thread::yield_now();
        }
        let t = self.player.position();
        let heard = self.heard().expect("sound without a break");
        assert!((heard.0 - t.0).abs() <= 2_000, "the sound heard {} is the playhead's {}", heard.0, t.0);
        assert!(self.player.wait_ready(LONG), "the picture caught up");
        let want = self.index.ordinal_at(self.player.position()).expect("inside the video");
        let shown = self.player.on_screen().expect("a frame on screen");
        assert_eq!(ordinal_of(&shown.picture), shown.ordinal, "the picture is its frame's");
        assert!(shown.ordinal.abs_diff(want) <= 1, "frame {} on screen, the playhead's is {want}", shown.ordinal);
    }
}

/// Play goes through what is here, stands where bytes are missing and says so, silent and still; when they come it goes on
/// by itself, picture and sound together.
#[test]
fn it_waits_says_so_and_goes_on() {
    let (far, mut r) = far();
    let mut view = view_of_media();
    view.transport_mut().set_source(PlaySource::Host);
    // the player follows the transport it drives, which plays too
    view.transport_mut().play(Speed::FORWARD);
    r.player.play(Speed::FORWARD);
    r.plays_past(1.0);
    assert_eq!(r.player.waiting(), None, "what is here plays");
    r.check_together();

    r.until(|r| r.player.waiting().is_some());
    assert_eq!(r.player.waiting(), Some(Missed::NotHere));
    assert_eq!(r.player.speed(), Some(Speed::FORWARD), "it still plays");
    let at = r.player.position();
    assert!(at > Tick(2 * S) && at <= Tick(3 * S), "it stands where the bytes end: {}", at.0);
    for _ in 0..240 {
        r.wall.step(FloatSecs::of(STEP_S));
        assert_eq!(r.out.play_what_is_there(STEP_SAMPLES), 0, "no sound while it waits");
        r.player.update();
        assert_eq!(r.player.position(), at, "the playhead stands");
        assert_eq!(r.player.waiting(), Some(Missed::NotHere), "and the word does not blink");
    }
    r.player.drive(&mut view).expect("driven");
    assert_eq!(view.transport().waiting(), Some(Missed::NotHere), "the transport is told");

    far.home.open_gate();
    r.plays_past(4.0);
    assert_eq!(r.player.waiting(), None);
    r.check_together();
    r.player.drive(&mut view).expect("driven");
    assert_eq!(view.transport().waiting(), None, "the transport is told");
    assert!(r.player.reader_fault().is_none(), "bytes that are away are no fault");
}

/// A seek, a pause and the end of the player answer while the readers wait for bytes that never come.
#[test]
fn a_seek_a_pause_and_a_drop_end_a_wait() {
    let (far, mut r) = far();
    let away = Tick(6 * S);
    r.player.seek(away);
    r.until(|r| r.player.waiting().is_some());
    r.player.seek(Tick(S));
    assert!(r.player.wait_ready(LONG), "the frame that is here");
    assert_eq!(r.player.on_screen().map(|f| f.ordinal), Some(30));
    assert_eq!(r.player.waiting(), None, "nothing is waited for");

    r.player.seek(away);
    r.player.play(Speed::FORWARD);
    r.until(|r| r.player.waiting().is_some());
    r.player.pause();
    assert_eq!((r.player.speed(), r.player.position()), (None, away), "paused where it stood");
    r.player.seek(Tick(S));
    r.player.play(Speed::FORWARD);
    r.plays_past(1.5);
    r.check_together();

    r.player.seek(away);
    r.until(|r| r.player.waiting().is_some());
    drop(r);
    far.home.open_gate();
}

/// Without the link play goes through what is here and then says that the other PC is not reached; once the link is back it
/// goes on by itself.
#[test]
fn it_outlives_a_lost_link() {
    let (far, mut r) = far();
    r.player.play(Speed::FORWARD);
    r.plays_past(1.0);
    far.set_down(true);
    r.until(|r| r.player.waiting().is_some());
    assert_eq!(r.player.waiting(), Some(Missed::Link), "the other PC is not reached");
    assert!(r.player.position() <= Tick(3 * S));
    far.home.open_gate();
    far.set_down(false);
    r.plays_past(4.0);
    assert_eq!(r.player.waiting(), None);
    r.check_together();
    assert!(r.player.reader_fault().is_none(), "a lost link is no fault of the media");
}

/// Files of this PC are never waited for: play starts at once.
#[test]
fn files_of_this_pc_start_at_once() {
    let dir = tempfile::tempdir().expect("a scratch folder");
    let path = dir.path().join(MEDIA);
    write_media(&path);
    let mut r = rig(&FileSystem::shared(), &path);
    r.player.play(Speed::FORWARD);
    assert!(r.player.on_sound_clock(), "the clock runs from the first frame");
    for _ in 0..60 {
        r.wall.step(FloatSecs::of(STEP_S));
        assert_eq!(r.out.play(STEP_SAMPLES), STEP_SAMPLES);
        assert!(r.player.wait_ready(Duration::from_secs(60)));
        assert_eq!(r.player.waiting(), None);
    }
    r.check_together();
}
