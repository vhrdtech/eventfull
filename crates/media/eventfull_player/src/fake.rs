//! Sound devices for tests (feature `fakes`): [FakeAudioOut] takes samples only when told, [PacedAudioOut] keeps a real
//! device's time on a manual wall clock.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use eventfull_sound::SoundShape;
use eventfull_time::FloatSecs;
use eventfull_view::PlayClock;

use crate::audio::{AudioFault, AudioOut, Heard, SoundFeed, Taken};

/// Values a [FakeAudioOut] keeps of what it played, the oldest dropped first.
pub const FAKE_KEPT_VALUES_MAX: usize = 1 << 22;

/// A sound device on a manual clock: [FakeAudioOut::play] takes the samples a stretch of play would take.
///
/// Its clock trails the sound it booked in the feed's generation by its latency. A callback can be cut in two, as a real device's is:
/// [FakeAudioOut::take] takes a buffer from the feed and [FakeAudioOut::book] books it, so a test reads the clock in
/// between. [FakeAudioOut::set_latency] steps the device's clock: back, ahead, or standing still while it books.
///
/// It waits for the player's reader to have the samples first (or to have all there is), so the outcome depends
/// only on what a test does, never on how fast the reader runs; `wait_max` bounds that wait against a hang.
#[derive(Debug)]
pub struct FakeAudioOut {
    shape: SoundShape,
    wait_max: Duration,
    state: Mutex<FakeState>,
}

#[derive(Debug, Default)]
struct FakeState {
    feed: Option<SoundFeed>,
    played: Vec<f32>,
    starts: u32,
    fault: Option<AudioFault>,
    /// Samples booked but not heard.
    held: u64,
    /// Buffers taken from the feed and not booked yet: a callback halfway.
    pending: Vec<Taken>,
    /// The generation booked last and its samples of sound booked.
    booked: Heard,
}

impl FakeAudioOut {
    /// A device of `shape` holding `held` samples between taking and playing them.
    pub fn new(shape: SoundShape, held: u64, wait_max: Duration) -> Self {
        Self {
            shape,
            wait_max,
            state: Mutex::new(FakeState { held, ..FakeState::default() }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, FakeState> {
        self.state.lock().expect("the fake device's lock is not poisoned")
    }

    /// One callback: takes `samples` samples from the feed, silence where it has none, and books them: the samples of
    /// sound taken.
    ///
    /// # Panics
    ///
    /// The player's sound reader did not fill the feed within `wait_max`.
    pub fn play(&self, samples: usize) -> usize {
        let n = self.take(samples);
        self.book();
        n
    }

    /// One callback as a real device makes it: takes what the feed has of `samples` samples and waits for no reader, so it
    /// may run dry. The samples of sound taken.
    pub fn play_what_is_there(&self, samples: usize) -> usize {
        let Some(feed) = self.lock().feed.clone() else { return 0 };
        let n = self.take_from(&feed, samples);
        self.book();
        n
    }

    /// The first half of a callback: takes `samples` samples from the feed, silence where it has none, without
    /// booking them: the samples of sound taken.
    ///
    /// # Panics
    ///
    /// The player's sound reader did not fill the feed within `wait_max`.
    pub fn take(&self, samples: usize) -> usize {
        let Some(feed) = self.lock().feed.clone() else { return 0 };
        assert!(feed.wait_for(samples, self.wait_max), "the sound reader did not fill {samples} samples in time");
        self.take_from(&feed, samples)
    }

    /// Takes `samples` samples from `feed`, silence where it has none: the samples of sound taken.
    fn take_from(&self, feed: &SoundFeed, samples: usize) -> usize {
        let mut out = vec![0.0; samples * usize::from(self.shape.channels.get())];
        let taken = feed.fill(&mut out);
        let mut s = self.lock();
        s.pending.push(taken);
        let kept = &mut s.played;
        kept.extend_from_slice(&out);
        if kept.len() > FAKE_KEPT_VALUES_MAX {
            let drop = kept.len() - FAKE_KEPT_VALUES_MAX;
            kept.drain(..drop);
        }
        taken.samples
    }

    /// The second half of a callback: books what [FakeAudioOut::take] took.
    pub fn book(&self) {
        let mut s = self.lock();
        for t in std::mem::take(&mut s.pending) {
            if t.generation != s.booked.generation {
                s.booked = Heard { generation: t.generation, samples: 0 };
            }
            s.booked.samples += t.samples as u64;
        }
    }

    /// Sets the samples booked but not heard: more steps the device's clock back (or holds it while a buffer is
    /// booked), fewer moves it ahead.
    pub fn set_latency(&self, samples: u64) {
        self.lock().held = samples;
    }

    /// Everything it played, silence included, channels interleaved: at most [FAKE_KEPT_VALUES_MAX] values.
    pub fn played(&self) -> Vec<f32> {
        self.lock().played.clone()
    }

    /// Forgets what it played.
    pub fn clear_played(&self) {
        self.lock().played.clear();
    }

    /// Times it was started.
    pub fn starts(&self) -> u32 {
        self.lock().starts
    }

    /// Whether it holds a feed now.
    pub fn is_started(&self) -> bool {
        self.lock().feed.is_some()
    }

    /// Fails as a lost device would.
    pub fn fail(&self, message: &str) {
        let mut s = self.lock();
        s.fault = Some(AudioFault { message: message.to_owned() });
        s.feed = None;
    }
}

impl AudioOut for FakeAudioOut {
    fn shape(&self) -> SoundShape {
        self.shape
    }

    fn start(&self, feed: SoundFeed) -> Result<(), AudioFault> {
        let mut s = self.lock();
        if let Some(f) = &s.fault {
            return Err(f.clone());
        }
        s.feed = Some(feed);
        s.starts += 1;
        Ok(())
    }

    fn stop(&self) {
        self.lock().feed = None;
    }

    fn heard(&self) -> Heard {
        let s = self.lock();
        Heard {
            generation: s.booked.generation,
            samples: s.booked.samples.saturating_sub(s.held),
        }
    }

    /// Its latency in samples at its rate: the time the samples booked but not heard take to play.
    fn latency(&self) -> Duration {
        Duration::from_secs_f64(self.lock().held as f64 / f64::from(self.shape.rate.get()))
    }

    fn fault(&self) -> Option<AudioFault> {
        self.lock().fault.clone()
    }
}

/// Buffers a [PacedAudioOut] remembers while they play; the oldest go first.
const PACED_SEGMENTS_MAX: usize = 64;

/// How a [PacedAudioOut] keeps time: when it starts calling back, how much each callback takes, and how long a buffer
/// waits before it is heard.
#[derive(Debug, Clone, Copy)]
pub struct DevicePace {
    /// The time from [AudioOut::start] to the first callback.
    pub start_latency: FloatSecs,
    /// Samples each callback takes: the device's period.
    pub callback_samples: usize,
    /// The time from a callback until its buffer's first sample is heard: the sound queued in the device.
    pub delay: FloatSecs,
    /// How much more its [AudioOut::latency] says than the truth: a real device's estimate is off by up to a period.
    pub misreport: FloatSecs,
}

impl PartialEq for DevicePace {
    fn eq(&self, other: &Self) -> bool {
        self.start_latency.get() == other.start_latency.get()
            && self.callback_samples == other.callback_samples
            && self.delay.get() == other.delay.get()
            && self.misreport.get() == other.misreport.get()
    }
}

/// A sound device on a manual wall clock that keeps time as a real one does.
///
/// Its first callback comes [DevicePace::start_latency] after it starts, each callback takes a whole
/// [DevicePace::callback_samples], and a buffer is heard [DevicePace::delay] after its callback, one sample after another at the
/// device's rate.
///
/// [PacedAudioOut::run] makes the callbacks due by the clock's time, so a test calls it after moving the clock on, as a
/// device's thread runs between two frames. Each callback waits for the player's reader first, as
/// [FakeAudioOut::take] does. The sound heard by a time is exact: the buffer playing then, as far as its samples went.
pub struct PacedAudioOut {
    shape: SoundShape,
    pace: DevicePace,
    clock: Arc<dyn PlayClock>,
    wait_max: Duration,
    state: Mutex<PacedState>,
}

#[derive(Debug, Default)]
struct PacedState {
    feed: Option<SoundFeed>,
    /// The time of the next callback, while started.
    next: Option<FloatSecs>,
    /// It calls back no more, and does not say so.
    frozen: bool,
    /// Buffers called back and maybe not heard yet, oldest first.
    segments: VecDeque<PacedSegment>,
    /// The feed's generation taken last and its samples of sound taken.
    taken: Heard,
    /// Frames called back, sound and silence.
    frames: u64,
    played: Vec<f32>,
    /// Values dropped from the front of `played`.
    dropped: usize,
    fault: Option<AudioFault>,
}

/// One callback's buffer: when its first sample is heard and the sound in it.
#[derive(Debug, Clone, Copy)]
struct PacedSegment {
    heard_from: FloatSecs,
    /// Its first frame among all called back.
    frame: u64,
    generation: u64,
    /// Sound samples of its generation taken before this buffer.
    sound_from: u64,
    /// Sound samples at the buffer's start; silence after them.
    sound: u64,
}

impl core::fmt::Debug for PacedAudioOut {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("PacedAudioOut")
            .field("shape", &self.shape)
            .field("pace", &self.pace)
            .finish_non_exhaustive()
    }
}

impl PacedAudioOut {
    /// A device of `shape` keeping `pace` on `clock`.
    ///
    /// # Panics
    ///
    /// A period of 0 samples, or a start latency or delay that is negative or not finite.
    pub fn new(shape: SoundShape, pace: DevicePace, clock: Arc<dyn PlayClock>, wait_max: Duration) -> Self {
        assert!(pace.callback_samples > 0, "a device takes at least a sample a callback");
        assert!(pace.start_latency.get().is_finite(), "the start latency is a time");
        assert!(pace.start_latency.get() >= 0.0, "the start latency is a time ahead");
        assert!(pace.delay.get().is_finite(), "the delay is a time");
        assert!(pace.delay.get() >= 0.0, "the delay is a time ahead");
        assert!(pace.misreport.get().is_finite(), "the latency's error is a time");
        Self {
            shape,
            pace,
            clock,
            wait_max,
            state: Mutex::new(PacedState::default()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, PacedState> {
        self.state.lock().expect("the fake device's lock is not poisoned")
    }

    /// The time a callback's samples take to play.
    fn callback_time(&self) -> FloatSecs {
        FloatSecs::of(self.pace.callback_samples as f64 / f64::from(self.shape.rate.get()))
    }

    /// Makes every callback due by the clock's time: the samples of sound they took.
    ///
    /// # Panics
    ///
    /// The player's sound reader did not fill the feed within `wait_max`.
    pub fn run(&self) -> usize {
        let now = self.clock.now();
        let mut sound = 0;
        loop {
            let (feed, at) = {
                let s = self.lock();
                match (&s.feed, s.next) {
                    (Some(feed), Some(at)) if !s.frozen && at.get() <= now.get() => (feed.clone(), at),
                    _ => return sound,
                }
            };
            sound += self.call_back(&feed, at);
        }
    }

    /// One callback at `at`: a period from `feed`, heard from [DevicePace::delay] later.
    fn call_back(&self, feed: &SoundFeed, at: FloatSecs) -> usize {
        assert!(
            feed.wait_for(self.pace.callback_samples, self.wait_max),
            "the sound reader did not fill a period in time"
        );
        let mut out = vec![0.0; self.pace.callback_samples * usize::from(self.shape.channels.get())];
        let taken = feed.fill(&mut out);
        let mut s = self.lock();
        if taken.generation != s.taken.generation {
            s.taken = Heard { generation: taken.generation, samples: 0 };
        }
        if s.segments.len() == PACED_SEGMENTS_MAX {
            s.segments.pop_front();
        }
        let segment = PacedSegment {
            heard_from: at + self.pace.delay,
            frame: s.frames,
            generation: taken.generation,
            sound_from: s.taken.samples,
            sound: taken.samples as u64,
        };
        s.segments.push_back(segment);
        s.taken.samples += taken.samples as u64;
        s.next = Some(at + self.callback_time());
        s.frames += self.pace.callback_samples as u64;
        s.played.extend_from_slice(&out);
        if s.played.len() > FAKE_KEPT_VALUES_MAX {
            let drop = s.played.len() - FAKE_KEPT_VALUES_MAX;
            s.played.drain(..drop);
            s.dropped += drop;
        }
        taken.samples
    }

    /// Stops calling back without a fault, as an output just removed does, or with false goes on from now.
    pub fn freeze(&self, frozen: bool) {
        let now = self.clock.now();
        let mut s = self.lock();
        s.frozen = frozen;
        if !frozen && s.feed.is_some() {
            s.next = Some(now);
        }
    }

    /// Fails as a lost device would: it calls back no more.
    pub fn fail(&self, message: &str) {
        let mut s = self.lock();
        s.fault = Some(AudioFault { message: message.to_owned() });
        s.feed = None;
        s.next = None;
    }

    /// Everything it played, silence included, channels interleaved: at most [FAKE_KEPT_VALUES_MAX] values.
    pub fn played(&self) -> Vec<f32> {
        self.lock().played.clone()
    }

    /// The first channel's value heard now, sound or silence; none before the first buffer is heard or once it is no
    /// longer kept.
    pub fn hearing(&self) -> Option<f32> {
        let now = self.clock.now();
        let rate = f64::from(self.shape.rate.get());
        let s = self.lock();
        let g = s.segments.iter().rev().find(|g| g.heard_from.get() <= now.get())?;
        let into = (((now - g.heard_from).get() * rate).floor() as u64).min(self.pace.callback_samples as u64 - 1);
        let value = usize::try_from(g.frame + into).ok()? * usize::from(self.shape.channels.get());
        s.played.get(value.checked_sub(s.dropped)?).copied()
    }
}

impl AudioOut for PacedAudioOut {
    fn shape(&self) -> SoundShape {
        self.shape
    }

    fn start(&self, feed: SoundFeed) -> Result<(), AudioFault> {
        let mut s = self.lock();
        if let Some(f) = &s.fault {
            return Err(f.clone());
        }
        s.feed = Some(feed);
        s.next = Some(self.clock.now() + self.pace.start_latency);
        Ok(())
    }

    fn stop(&self) {
        let mut s = self.lock();
        s.feed = None;
        s.next = None;
    }

    fn heard(&self) -> Heard {
        let now = self.clock.now();
        let rate = f64::from(self.shape.rate.get());
        let s = self.lock();
        let playing = s.segments.iter().rev().find(|g| g.heard_from.get() <= now.get());
        playing.map_or_else(Heard::default, |g| {
            let into = ((now - g.heard_from).get() * rate).floor() as u64;
            Heard {
                generation: g.generation,
                samples: g.sound_from + into.min(g.sound),
            }
        })
    }

    fn fault(&self) -> Option<AudioFault> {
        self.lock().fault.clone()
    }

    /// From now to the next callback's buffer heard, [DevicePace::misreport] off.
    fn latency(&self) -> Duration {
        let now = self.clock.now();
        let next = self.lock().next;
        let latency = next.map_or(0.0, |n| (n + self.pace.delay - now + self.pace.misreport).get());
        Duration::from_secs_f64(latency.max(0.0))
    }
}
