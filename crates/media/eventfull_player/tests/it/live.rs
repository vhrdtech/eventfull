//! A player with sound only over a run being written: its extent is the run's live edge, its sound is made from the
//! run and read only up to the edge. Play stands at the edge and goes on as the edge moves, pauses at the end once the
//! run is closed; seek and scrub stay within the edge; a view is driven over it. A fake device and a manual wall clock:
//! every outcome follows from the steps the test takes.

use std::num::{NonZeroU16, NonZeroU32};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::time::Duration;

use eventfull_player::{AudioOut, Extent, ExtentSource, FakeAudioOut, NoVideo, Player, PlayerError, PlayerInput, PlayerSettings};
use eventfull_sound::{AudioInfo, SoundRead, SoundShape, SoundStream};
use eventfull_time::{AxisAnchor, Clock, ClockKey, ClockOrigin, FloatSecs, Rate, Tick, TickSpan};
use eventfull_view::{ManualPlayClock, PlaySource, Speed, ViewState, Window};
use exact_units::{Magnitude, Millis};

use crate::fakes::{RATE, Refused, tick_value, value_tick};

const S: i64 = 1_000_000_000;
/// Against a hang only: every wait ends on a condition long before.
const WAIT: Duration = Duration::from_secs(60);
/// A 120th of a second of sound and of the wall clock.
const STEP_SAMPLES: usize = 400;
const STEP_S: f64 = 1.0 / 120.0;

fn shape() -> SoundShape {
    SoundShape {
        rate: NonZeroU32::new(RATE).expect("not 0"),
        channels: NonZeroU16::new(1).expect("not 0"),
    }
}

/// A run being written from tick 0: what its writer covered so far (`Store::covered`), and whether it still writes.
pub struct Run {
    covered: AtomicI64,
    live: AtomicBool,
    /// A sample was asked past the covered ticks while the run was live.
    asked_past: AtomicBool,
}

impl Run {
    pub fn new(covered: i64) -> Arc<Self> {
        Arc::new(Self {
            covered: AtomicI64::new(covered),
            live: AtomicBool::new(true),
            asked_past: AtomicBool::new(false),
        })
    }

    pub fn cover_to(&self, t: i64) {
        self.covered.store(t, Ordering::Release);
    }

    pub fn close(&self) {
        self.live.store(false, Ordering::Release);
    }
}

impl ExtentSource for Run {
    fn extent(&self) -> Extent {
        let end = Tick(self.covered.load(Ordering::Acquire));
        Extent {
            span: TickSpan::new(Tick(0), end).expect("covered from 0"),
            live: self.live.load(Ordering::Acquire),
        }
    }
}

/// Sound a host makes from its run: the sample at tick `t` is [tick_value] of `t`. It notes a sample asked past what
/// the run covered while the run was live.
struct RunSound {
    info: AudioInfo,
    run: Arc<Run>,
}

struct RunStream {
    span: TickSpan,
    next: i64,
    run: Arc<Run>,
}

impl SoundStream for RunStream {
    type Error = Refused;

    fn shape(&self) -> SoundShape {
        shape()
    }

    fn start(&self) -> Tick {
        self.span.start()
    }

    fn read(&mut self, out: &mut [f32]) -> Result<usize, Refused> {
        let mut n = 0;
        for o in out.iter_mut() {
            let t = shape().tick_of(self.span.start(), self.next).ok_or(Refused)?;
            if t >= self.span.end() {
                break;
            }
            if self.run.live.load(Ordering::Acquire) && t.0 >= self.run.covered.load(Ordering::Acquire) {
                self.run.asked_past.store(true, Ordering::Release);
            }
            *o = tick_value(t);
            self.next += 1;
            n += 1;
        }
        Ok(n)
    }
}

impl SoundRead for RunSound {
    type Error = Refused;
    type Stream<'r> = RunStream;

    fn info(&self) -> &AudioInfo {
        &self.info
    }

    fn sound(&mut self, span: TickSpan, shape: SoundShape) -> Result<RunStream, Refused> {
        if shape != self.info.shape() {
            return Err(Refused);
        }
        Ok(RunStream { span, next: 0, run: Arc::clone(&self.run) })
    }
}

struct Rig {
    player: Player,
    out: Arc<FakeAudioOut>,
    wall: ManualPlayClock,
    run: Arc<Run>,
}

/// A sound-only player over a run covered up to `covered`, on a device without latency: the sample heard is the last
/// one taken.
///
/// The sound is bare, without the fades of a wait at the edge, so every value heard tells its tick.
fn rig(covered: i64) -> Rig {
    rig_with(covered, PlayerSettings { hole_fade: Millis::new(0), ..PlayerSettings::default() })
}

/// [rig] with `settings`.
fn rig_with(covered: i64, settings: PlayerSettings) -> Rig {
    let run = Run::new(covered);
    let out = Arc::new(FakeAudioOut::new(shape(), 0, WAIT));
    let wall = ManualPlayClock::new();
    let sound = RunSound {
        info: AudioInfo { rate: shape().rate, channels: shape().channels, length: None },
        run: Arc::clone(&run),
    };
    let player = Player::new(PlayerInput::<NoVideo, _> {
        video: None,
        sound: Some(sound),
        out: Some(Arc::clone(&out) as Arc<dyn AudioOut>),
        wall: Arc::new(wall.clone()),
        clock: ClockKey(1),
        extent: Some(Arc::clone(&run) as Arc<dyn ExtentSource>),
        settings,
        repaint: None,
    })
    .expect("a player with sound only");
    Rig { player, out, wall, run }
}

impl Rig {
    /// A 120th of a second: the wall clock moves, the device takes its samples, the player reads its clock.
    fn step(&mut self) {
        self.wall.step(FloatSecs::of(STEP_S));
        self.out.play(STEP_SAMPLES);
        assert!(self.player.update().is_none(), "nothing on screen without video");
    }

    fn steps(&mut self, n: usize) {
        for _ in 0..n {
            self.step();
        }
    }

    /// The sound the device played since the last call, silence dropped: the tick of each sample.
    fn heard_ticks(&self) -> Vec<Tick> {
        let played = self.out.played();
        self.out.clear_played();
        played.into_iter().filter(|v| *v != 0.0).map(value_tick).collect()
    }

    /// The device played `n` samples since the last call, following on from tick `from`.
    fn hear(&self, n: usize, from: i64, what: &str) {
        let heard = self.heard_ticks();
        assert_eq!(heard.len(), n, "{what}: samples heard");
        assert_on_from(&heard, from, what);
    }
}

/// The tick of sample `k` of sound from `from`.
fn sample(from: i64, k: i64) -> Tick {
    shape().tick_of(Tick(from), k).expect("inside the clock")
}

/// Ticks follow on sample by sample from `from`, to the microsecond the values hold.
fn assert_on_from(ticks: &[Tick], from: i64, what: &str) {
    for (k, t) in ticks.iter().enumerate() {
        let want = sample(from, i64::try_from(k).expect("small"));
        assert!((t.0 - want.0).abs() < 1_000, "{what}: sample {k} is at {} not {}", t.0, want.0);
    }
}

#[test]
fn a_player_without_video_needs_an_extent() {
    let wall = ManualPlayClock::new();
    let made = Player::new(PlayerInput::<NoVideo, RunSound> {
        video: None,
        sound: None,
        out: None,
        wall: Arc::new(wall),
        clock: ClockKey(1),
        extent: None,
        settings: PlayerSettings::default(),
        repaint: None,
    });
    assert!(matches!(made, Err(PlayerError::NoExtent)), "refused without an extent");
}

#[test]
fn sound_only_play_stands_at_the_live_edge_and_goes_on_as_the_run_grows() {
    let mut r = rig(S / 2);
    assert!(!r.player.has_video());
    assert!(r.player.frames().is_none(), "no frame source without video");
    assert!(r.player.is_live());
    assert_eq!(r.player.extent(), TickSpan::new(Tick(0), Tick(S / 2)).expect("a span"));
    assert_eq!(r.player.position(), Tick(0), "paused at the run's start");

    r.player.play(Speed::FORWARD);
    r.steps(30);
    assert!(r.player.on_sound_clock());
    assert_eq!(r.player.position(), sample(0, 30 * 400), "the clock is the sample heard");

    // 0.5 s of sound is 60 steps: the rest play silence, the playhead stands at the edge, still playing
    r.steps(40);
    let edge = Tick(S / 2 - 1);
    assert_eq!(r.player.position(), edge, "the playhead stands at the live edge");
    assert_eq!(r.player.speed(), Some(Speed::FORWARD), "the live edge does not pause play");
    // every sample up to the edge; sample 0's value is silence's
    r.hear(24_000 - 1, sample(0, 1).0, "up to the edge");

    // the writer covers another half second: the sound goes on where it stood
    r.run.cover_to(S);
    r.player.update();
    r.steps(30);
    assert_eq!(r.player.position(), sample(0, 24_000 + 30 * 400), "play went on from the edge");
    r.hear(30 * 400, S / 2, "after the edge moved");

    // the run closes: play ends at its end and pauses there
    r.run.close();
    r.steps(40);
    assert!(!r.player.is_live());
    assert_eq!(r.player.speed(), None, "the closed run's end pauses play");
    assert_eq!(r.player.position(), Tick(S - 1));
    assert!(!r.run.asked_past.load(Ordering::Acquire), "the sound was never asked past the live edge");
}

#[test]
fn seek_and_scrub_on_a_live_run_stay_within_its_edge() {
    let mut r = rig(2 * S);
    r.player.play(Speed::FORWARD);
    r.steps(30);
    r.heard_ticks();

    // a scrub while playing seeks: the sound starts again where it put the playhead
    r.player.scrub(Tick(3 * S / 2));
    assert_eq!(r.player.position(), Tick(3 * S / 2));
    r.steps(12);
    assert_eq!(r.player.position(), sample(3 * S / 2, 12 * 400));
    r.hear(12 * 400, 3 * S / 2, "after the scrub");

    // past the edge: the playhead stands at the edge, still playing, and goes on once the edge moves
    r.player.seek(Tick(5 * S));
    assert_eq!(r.player.position(), Tick(2 * S - 1), "a seek past the edge stops at it");
    r.steps(5);
    assert_eq!(r.player.position(), Tick(2 * S - 1));
    r.hear(1, 2 * S - 1, "one sample before the edge, none past it");
    assert_eq!(r.player.speed(), Some(Speed::FORWARD));
    r.run.cover_to(3 * S);
    r.player.update();
    r.steps(6);
    assert_eq!(r.player.position(), sample(2 * S - 1, 1 + 6 * 400));

    // paused, a scrub moves the playhead at once: no frame to settle
    r.player.pause();
    r.player.scrub(Tick(S * 3 / 4));
    assert_eq!(r.player.position(), Tick(S * 3 / 4));
    assert_eq!(r.player.settles_in(), None, "no exact frame waits without video");
    r.steps(5);
    assert_eq!(r.player.position(), Tick(S * 3 / 4), "paused");
    assert!(!r.run.asked_past.load(Ordering::Acquire), "the sound was never asked past the live edge");
}

#[test]
fn a_sound_only_player_drives_a_view_over_a_growing_run() {
    let mut r = rig(S);
    let clock =
        Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Free, Rate::new(Magnitude::pow10(9)), "run".to_owned()).expect("valid");
    let window = Window::new(AxisAnchor::new(ClockKey(1), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(4.0)).expect("valid");
    let mut view = ViewState::new(clock, window).expect("same clock");
    r.player.drive(&mut view).expect("driven");
    assert_eq!(view.transport().source(), PlaySource::Host);

    // the person puts the cursor and plays: the playhead follows the sound heard
    view.set_cursor(Some(Tick(S / 4)));
    view.transport_mut().play(Speed::FORWARD);
    r.player.drive(&mut view).expect("driven");
    assert_eq!(r.player.position(), Tick(S / 4), "the cursor seeks");
    for _ in 0..12 {
        r.wall.step(FloatSecs::of(STEP_S));
        r.out.play(STEP_SAMPLES);
        r.player.drive(&mut view).expect("driven");
        assert_eq!(view.cursor(), Some(r.player.position()), "the view's playhead is the player's");
    }
    assert_eq!(r.player.position(), sample(S / 4, 12 * 400));

    // play reaches the edge and stands there; the run grows and play goes on, the view's transport playing all along
    for _ in 0..100 {
        r.wall.step(FloatSecs::of(STEP_S));
        r.out.play(STEP_SAMPLES);
        r.player.drive(&mut view).expect("driven");
    }
    assert_eq!(view.cursor(), Some(Tick(S - 1)));
    assert_eq!(view.transport().playing(), Some(Speed::FORWARD), "the live edge does not pause the view");
    r.run.cover_to(2 * S);
    r.player.drive(&mut view).expect("driven");
    for _ in 0..6 {
        r.wall.step(FloatSecs::of(STEP_S));
        r.out.play(STEP_SAMPLES);
        r.player.drive(&mut view).expect("driven");
    }
    // 36 000 samples from a quarter second reach the old edge
    assert_eq!(view.cursor(), Some(sample(S / 4, 36_000 + 6 * 400)), "the view follows play past the old edge");
}

/// The most two samples in a row differ by.
fn largest_step(played: &[f32]) -> f32 {
    played.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max)
}

#[test]
fn a_wait_at_the_live_edge_dies_away_and_comes_back_without_a_step() {
    let mut r = rig_with(S / 2, PlayerSettings::default());
    r.player.play(Speed::FORWARD);
    // 0.5 s is 60 steps: ten more reach the live edge, the hole begins between two callbacks
    r.steps(70);
    assert_eq!(r.player.position(), Tick(S / 2 - 1), "the fade is no sound heard");
    r.run.cover_to(S);
    r.player.update();
    r.steps(30);
    assert_eq!(r.player.position(), sample(0, 24_000 + 30 * 400), "nor is it on the way back");

    let played = r.out.played();
    let (before, after) = (24_000, 70 * STEP_SAMPLES);
    let fade = 240;
    let loud = tick_value(sample(0, 24_000 - 1));
    assert!(loud.abs() > 0.02, "a hole cut there would click: {loud}");
    let smooth = loud.abs() / 100.0;
    let hole = &played[before - 1..=before + fade];
    assert!(largest_step(hole) < smooth, "dies away: a step of {}", largest_step(hole));
    assert!(played[before + fade..after].iter().all(|v| *v == 0.0), "then silence");
    let back = &played[after - 1..after + fade];
    assert!(largest_step(back) < smooth, "comes back: a step of {}", largest_step(back));
    let whole = after + fade;
    assert_eq!(
        played[whole],
        tick_value(sample(0, 24_000 + i64::try_from(fade).expect("small"))),
        "and is the bare sound again"
    );
}
