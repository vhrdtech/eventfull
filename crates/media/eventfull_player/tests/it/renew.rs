//! The sound renewed while it plays: a mix whose parts change under a player. The old sound plays on until the new one is
//! ready and crosses over to it, a late one leaves silence with the playhead going on, and a take that begins has its start.
//! A fake device, a manual wall clock and a source the test holds back: no outcome hangs on how fast a reader runs.

use std::num::{NonZeroU16, NonZeroU32};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use eventfull_player::{
    AudioOut, Extent, ExtentSource, FakeAudioOut, NoVideo, Player, PlayerInput, PlayerSettings, ReaderKind, RenewalState, Renewed,
};
use eventfull_sound::{AudioInfo, SoundRead, SoundShape, SoundStream};
use eventfull_time::{ClockKey, FloatSecs, Tick, TickSpan};
use eventfull_view::{ManualPlayClock, Speed};

use crate::fakes::{Gate, RATE, Refused};
use crate::live::Run;

const S: i64 = 1_000_000_000;
/// Against a hang only: every wait ends on a condition long before.
const WAIT: Duration = Duration::from_secs(60);
/// A 120th of a second of sound and of the wall clock.
const STEP_SAMPLES: usize = 400;
const STEP_S: f64 = 1.0 / 120.0;
/// Samples of a renewal's fade and of a hole's at 48 kHz.
const FADE: usize = 480;
const HOLE: usize = 240;

fn shape() -> SoundShape {
    SoundShape {
        rate: NonZeroU32::new(RATE).expect("not 0"),
        channels: NonZeroU16::new(1).expect("not 0"),
    }
}

/// The tick of sample `k` of the media.
fn sample(k: usize) -> Tick {
    shape().tick_of(Tick(0), i64::try_from(k).expect("small")).expect("inside the clock")
}

/// What the mix is made of now; a stream keeps what it was opened with, as a host's mix does.
#[derive(Debug, Default)]
struct Parts {
    /// The level of the track that always plays.
    level: f32,
    /// A take: where it begins and its level.
    take: Option<(Tick, f32)>,
    /// Where the sound ends; none: it goes on.
    ends: Option<Tick>,
    /// Opening it fails.
    fails: bool,
    /// Where set, the next opening says it arrived and waits.
    gate: Option<Gate>,
    /// The level of every opening.
    opened: Vec<f32>,
    dropped: bool,
}

#[derive(Debug, Clone, Default)]
struct Mix(Arc<Mutex<Parts>>);

impl Mix {
    fn parts(&self) -> MutexGuard<'_, Parts> {
        self.0.lock().expect("not poisoned")
    }

    /// Holds the next opening: it says so on the first, and goes on by the second.
    fn hold(&self) -> (Receiver<()>, Sender<()>) {
        let (arrived, at_gate) = channel();
        let (open, opens) = channel();
        self.parts().gate = Some((arrived, opens));
        (at_gate, open)
    }
}

struct MixSound {
    info: AudioInfo,
    mix: Mix,
}

impl Drop for MixSound {
    fn drop(&mut self) {
        self.mix.parts().dropped = true;
    }
}

struct MixStream {
    start: Tick,
    end: Tick,
    next: i64,
    level: f32,
    take: Option<(Tick, f32)>,
}

impl SoundStream for MixStream {
    type Error = Refused;

    fn shape(&self) -> SoundShape {
        shape()
    }

    fn start(&self) -> Tick {
        self.start
    }

    fn read(&mut self, out: &mut [f32]) -> Result<usize, Refused> {
        let mut n = 0;
        for o in out.iter_mut() {
            let t = shape().tick_of(self.start, self.next).ok_or(Refused)?;
            if t >= self.end {
                break;
            }
            let take = self.take.filter(|(from, _)| *from <= t).map_or(0.0, |(_, level)| level);
            *o = self.level + take;
            self.next += 1;
            n += 1;
        }
        Ok(n)
    }
}

impl SoundRead for MixSound {
    type Error = Refused;
    type Stream<'r> = MixStream;

    fn info(&self) -> &AudioInfo {
        &self.info
    }

    fn sound(&mut self, span: TickSpan, _: SoundShape) -> Result<MixStream, Refused> {
        let (stream, fails, gate) = {
            let mut p = self.mix.parts();
            let level = p.level;
            p.opened.push(level);
            let end = p.ends.map_or(span.end(), |e| e.min(span.end()));
            let stream = MixStream { start: span.start(), end, next: 0, level, take: p.take };
            (stream, p.fails, p.gate.take())
        };
        if let Some((arrived, open)) = gate {
            arrived.send(()).expect("the test waits");
            open.recv().expect("the test opens the gate");
        }
        if fails { Err(Refused) } else { Ok(stream) }
    }
}

/// Ten seconds of a closed run.
struct Whole;

impl ExtentSource for Whole {
    fn extent(&self) -> Extent {
        Extent {
            span: TickSpan::new(Tick(0), Tick(10 * S)).expect("a span"),
            live: false,
        }
    }
}

struct Rig {
    player: Player,
    out: Arc<FakeAudioOut>,
    wall: ManualPlayClock,
    mix: Mix,
    /// Samples the device took from the feed or silence, since the first play.
    steps: usize,
}

/// A player over a mix at a level of 0.25, on a device without latency.
fn rig(extent: Arc<dyn ExtentSource>) -> Rig {
    let mix = Mix::default();
    mix.parts().level = 0.25;
    let out = Arc::new(FakeAudioOut::new(shape(), 0, WAIT));
    let wall = ManualPlayClock::new();
    let player = Player::new(PlayerInput::<NoVideo, _> {
        video: None,
        sound: Some(MixSound {
            info: AudioInfo { rate: shape().rate, channels: shape().channels, length: None },
            mix: mix.clone(),
        }),
        out: Some(Arc::clone(&out) as Arc<dyn AudioOut>),
        wall: Arc::new(wall.clone()),
        clock: ClockKey(1),
        extent: Some(extent),
        settings: PlayerSettings::default(),
        repaint: None,
    })
    .expect("a player with sound only");
    Rig { player, out, wall, mix, steps: 0 }
}

impl Rig {
    /// Steps of 1/120 s in which the device waits for the reader.
    fn steps(&mut self, n: usize) {
        for _ in 0..n {
            self.wall.step(FloatSecs::of(STEP_S));
            self.out.play(STEP_SAMPLES);
            self.player.update();
            self.steps += 1;
        }
    }

    /// Steps of 1/120 s in which the device takes what is there; the playhead moves on in each.
    fn steps_unwaited(&mut self, n: usize) {
        for _ in 0..n {
            let before = self.player.position();
            self.wall.step(FloatSecs::of(STEP_S));
            self.out.play_what_is_there(STEP_SAMPLES);
            self.player.update();
            assert!(self.player.position() > before, "the playhead stands at {}", before.0);
            self.steps += 1;
        }
    }

    /// Changes the level and renews the sound.
    fn renew_at(&mut self, level: f32) -> Renewed {
        self.mix.parts().level = level;
        self.player.renew_sound()
    }

    /// The playhead is at every sample the device took.
    fn assert_in_step(&mut self, what: &str) {
        let want = sample(self.steps * STEP_SAMPLES);
        assert_eq!(self.player.position(), want, "{what}: the playhead is the sample heard");
    }
}

/// No two samples in a row of `played` differ by more than a fade of `level` over `samples`.
fn assert_smooth(played: &[f32], level: f32, samples: usize) {
    let most = level / samples as f32 + 1e-5;
    for (k, w) in played.windows(2).enumerate() {
        assert!((w[1] - w[0]).abs() <= most, "a step from {} to {} at sample {k}", w[0], w[1]);
    }
}

#[test]
fn a_changed_mix_crosses_over_without_a_gap_or_a_step() {
    let mut r = rig(Arc::new(Whole));
    r.player.play(Speed::FORWARD);
    r.steps(12);
    assert_eq!(r.player.renewal(), None);
    assert_eq!(r.renew_at(0.5), Renewed::Crossing);
    assert!(r.player.wait_renewed(WAIT), "the new sound is ready");
    assert_eq!(r.player.renewal(), None);
    r.assert_in_step("after the renewal");
    r.steps(12);
    r.assert_in_step("after the crossfade");

    let played = r.out.played();
    let seam = 12 * STEP_SAMPLES;
    assert!(played[..seam].iter().all(|v| *v == 0.25), "the old sound up to the call");
    assert!(played[seam] > 0.25, "the new one from the next sample");
    assert_smooth(&played, 0.25, FADE);
    assert!(played[seam + FADE..].iter().all(|v| *v == 0.5), "the new sound after its fade");
    assert_eq!(r.out.starts(), 1, "the device plays on");
}

#[test]
fn a_take_that_begins_while_others_play_has_its_start() {
    let mut r = rig(Arc::new(Whole));
    r.player.play(Speed::FORWARD);
    r.steps(12);
    // it begins within what the feed holds of the mix without it
    r.mix.parts().take = Some((sample(12_000), 0.5));
    assert_eq!(r.player.renew_sound(), Renewed::Crossing);
    assert!(r.player.wait_renewed(WAIT));
    r.steps(30);
    r.assert_in_step("over the take's start");

    let played = r.out.played();
    assert!(played[..12_000].iter().all(|v| *v == 0.25), "the others alone, untouched");
    assert!(played[12_000..].iter().all(|v| *v == 0.75), "the take from its first sample");
}

#[test]
fn calls_during_a_renewal_return_at_once_and_open_the_source_once_more() {
    let mut r = rig(Arc::new(Whole));
    r.player.play(Speed::FORWARD);
    r.steps(12);
    let (at_gate, open) = r.mix.hold();
    r.renew_at(0.5);
    at_gate.recv().expect("the reader opens the source");
    // the reader is held: a call that waited for it would hang here
    for level in [0.625, 0.75, 1.0] {
        assert_eq!(r.renew_at(level), Renewed::Crossing);
    }
    assert_eq!(r.player.renewal(), Some(RenewalState::Waiting));
    open.send(()).expect("the reader waits");
    assert!(r.player.wait_renewed(WAIT));
    assert_eq!(r.mix.parts().opened, [0.25, 0.5, 1.0], "the first is finished, then one for all others");
    r.steps(12);
    r.assert_in_step("after both");
    let played = r.out.played();
    // both take over at the same sample: the two changes add up at most
    assert_smooth(&played, 0.25 + 0.75, FADE);
    assert_eq!(played.last(), Some(&1.0));
}

#[test]
fn a_late_sound_leaves_silence_while_the_playhead_goes_on() {
    let mut r = rig(Arc::new(Whole));
    r.player.play(Speed::FORWARD);
    r.steps(12);
    let (at_gate, open) = r.mix.hold();
    r.renew_at(0.5);
    at_gate.recv().expect("the reader opens the source");
    assert_eq!(r.player.renewal(), Some(RenewalState::Waiting));
    // a second: the feed holds half of one
    r.steps_unwaited(120);
    assert_eq!(r.player.renewal(), Some(RenewalState::Late));
    assert!(r.player.on_sound_clock());
    r.assert_in_step("in the silence");
    assert_eq!(r.out.played().last(), Some(&0.0));

    open.send(()).expect("the reader waits");
    assert!(r.player.wait_renewed(WAIT), "it catches up");
    r.steps(3);
    r.assert_in_step("after the silence");
    let played = r.out.played();
    assert_smooth(&played, 0.5, HOLE);
    assert_eq!(played.last(), Some(&0.5));
}

#[test]
fn a_source_that_fails_is_told_and_a_later_call_mends_it() {
    let mut r = rig(Arc::new(Whole));
    r.player.play(Speed::FORWARD);
    r.steps(12);
    r.mix.parts().fails = true;
    assert_eq!(r.renew_at(0.5), Renewed::Crossing);
    assert!(r.player.wait_renewed(WAIT), "the renewal is over");
    assert_eq!(r.player.reader_fault().map(|f| f.reader), Some(ReaderKind::Sound));

    // while the old sound still plays, the next call tries again
    r.mix.parts().fails = false;
    assert_eq!(r.player.renew_sound(), Renewed::Crossing);
    assert!(r.player.wait_renewed(WAIT));
    assert!(r.player.reader_fault().is_none(), "the fault is over");
    r.steps(12);
    r.assert_in_step("after the second try");
    assert_eq!(r.out.played().last(), Some(&0.5));
}

#[test]
fn after_a_failed_source_the_wall_clock_goes_on_and_a_call_starts_the_sound() {
    let mut r = rig(Arc::new(Whole));
    r.player.play(Speed::FORWARD);
    r.steps(12);
    r.mix.parts().fails = true;
    assert_eq!(r.renew_at(0.5), Renewed::Crossing);
    assert!(r.player.wait_renewed(WAIT));
    r.steps_unwaited(120);
    assert!(!r.player.on_sound_clock());
    assert_eq!(r.player.speed(), Some(Speed::FORWARD), "play goes on");
    assert_smooth(&r.out.played(), 0.5, HOLE);
    r.mix.parts().fails = false;
    assert_eq!(r.player.renew_sound(), Renewed::Anew);
    r.steps(3);
    assert!(r.player.on_sound_clock());
    assert!(r.player.reader_fault().is_none());
    assert_eq!(r.out.played().last(), Some(&0.5));
}

#[test]
fn old_sound_that_ends_during_a_renewal_does_not_end_play() {
    let mut r = rig(Arc::new(Whole));
    r.mix.parts().ends = Some(sample(8_000));
    r.player.play(Speed::FORWARD);
    r.steps(12);
    r.mix.parts().ends = None;
    let (at_gate, open) = r.mix.hold();
    assert_eq!(r.renew_at(0.5), Renewed::Crossing);
    at_gate.recv().expect("the reader opens the source");
    r.steps_unwaited(20);
    assert_eq!(r.player.speed(), Some(Speed::FORWARD));
    assert!(r.player.on_sound_clock(), "the sound is not over");
    r.assert_in_step("past the old sound's end");
    open.send(()).expect("the reader waits");
    assert!(r.player.wait_renewed(WAIT));
    r.steps(3);
    r.assert_in_step("in the new sound");
    assert_eq!(r.out.played().last(), Some(&0.5));
}

#[test]
fn a_live_edge_that_moves_during_a_renewal_holds_play_as_ever() {
    let run = Run::new(sample(24_000).0);
    let mut r = rig(Arc::clone(&run) as Arc<dyn ExtentSource>);
    r.player.play(Speed::FORWARD);
    r.steps(50);
    let (at_gate, open) = r.mix.hold();
    r.renew_at(0.5);
    at_gate.recv().expect("the reader opens the source");
    run.cover_to(sample(28_000).0);
    r.player.update();
    open.send(()).expect("the reader waits");
    assert!(r.player.wait_renewed(WAIT), "it is ready with what there is before the edge");
    r.steps(19);
    r.assert_in_step("before the edge");
    r.steps(6);
    assert_eq!(r.player.position(), Tick(sample(28_000).0 - 1), "play stands at the edge");
    assert_eq!(r.player.speed(), Some(Speed::FORWARD));

    // renewed while it stands there: nothing passes the edge, and play goes on from it
    assert_eq!(r.renew_at(0.75), Renewed::Crossing);
    assert!(r.player.wait_renewed(WAIT));
    r.steps(5);
    assert_eq!(r.player.position(), Tick(sample(28_000).0 - 1), "it stands on");
    run.cover_to(S);
    r.player.update();
    r.steps(10);
    assert_eq!(r.player.position(), sample(28_000 + 10 * STEP_SAMPLES));
    let played = r.out.played();
    assert_smooth(&played, 0.75, HOLE);
    assert_eq!(played.last(), Some(&0.75));
}

#[test]
fn a_renewal_at_double_speed_keeps_the_playhead_and_the_level() {
    let mut r = rig(Arc::new(Whole));
    r.player.play(Speed::new(2).expect("a speed"));
    r.steps(12);
    assert_eq!(r.renew_at(0.5), Renewed::Crossing);
    assert!(r.player.wait_renewed(WAIT));
    r.steps(24);
    assert_eq!(r.player.position(), sample(2 * 36 * STEP_SAMPLES));
    let played = r.out.played();
    assert_smooth(&played, 0.25, FADE);
    assert!(played.last().is_some_and(|v| (v - 0.5).abs() < 1e-4), "the new level at its own pitch");
}

#[test]
fn a_pause_or_a_seek_ends_the_renewal() {
    let mut r = rig(Arc::new(Whole));
    assert_eq!(r.renew_at(0.25), Renewed::Idle, "paused");
    r.player.play(Speed::FORWARD);
    r.steps(12);
    r.player.set_muted(true);
    assert_eq!(r.player.renew_sound(), Renewed::Idle, "muted");
    r.player.set_muted(false);
    r.steps(3);

    let (at_gate, open) = r.mix.hold();
    r.renew_at(0.5);
    at_gate.recv().expect("the reader opens the source");
    r.player.pause();
    assert_eq!(r.player.renewal(), None, "paused");
    assert!(r.player.wait_renewed(WAIT), "nothing to wait for");
    open.send(()).expect("the reader waits");
    r.out.clear_played();
    r.player.play(Speed::FORWARD);
    r.steps(3);
    assert!(r.out.played().iter().all(|v| *v == 0.5), "the next play is the new sound alone");

    let (at_gate, open) = r.mix.hold();
    r.renew_at(0.75);
    at_gate.recv().expect("the reader opens the source");
    r.player.seek(Tick(S));
    assert_eq!(r.player.renewal(), None, "a seek orders the sound anew");
    open.send(()).expect("the reader waits");
    r.out.clear_played();
    r.steps(3);
    assert!(r.out.played().iter().all(|v| *v == 0.75));
    assert_eq!(r.player.position(), Tick(S + sample(3 * STEP_SAMPLES).0));

    r.player.play(Speed::new(-1).expect("a speed"));
    assert_eq!(r.player.renew_sound(), Renewed::Idle, "backward");
}

#[test]
fn a_player_dropped_during_a_renewal_ends_its_reader() {
    let mut r = rig(Arc::new(Whole));
    r.player.play(Speed::FORWARD);
    r.steps(12);
    let (at_gate, open) = r.mix.hold();
    r.renew_at(0.5);
    at_gate.recv().expect("the reader opens the source");
    let Rig { player, mix, .. } = r;
    let opening = std::thread::spawn(move || open.send(()));
    drop(player);
    opening.join().expect("it ends").expect("the reader waited");
    assert!(mix.parts().dropped, "the reader let its source go");
}
