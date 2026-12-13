//! Sound devices for tests (feature `fakes`): [FakeAudioOut] takes samples only when told, [PacedAudioOut] keeps a real
//! device's time on a manual wall clock.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use eventfull_sound::SoundShape;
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
    latency: u64,
    /// Buffers taken from the feed and not booked yet: a callback halfway.
    pending: Vec<Taken>,
    /// The generation booked last and its samples of sound booked.
    booked: Heard,
}

impl FakeAudioOut {
    /// A device of `shape` holding `latency` samples between taking and playing them.
    pub fn new(shape: SoundShape, latency: u64, wait_max: Duration) -> Self {
        Self {
            shape,
            wait_max,
            state: Mutex::new(FakeState { latency, ..FakeState::default() }),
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

    /// The first half of a callback: takes `samples` samples from the feed, silence where it has none, without
    /// booking them: the samples of sound taken.
    ///
    /// # Panics
    ///
    /// The player's sound reader did not fill the feed within `wait_max`.
    pub fn take(&self, samples: usize) -> usize {
        let Some(feed) = self.lock().feed.clone() else { return 0 };
        assert!(feed.wait_for(samples, self.wait_max), "the sound reader did not fill {samples} samples in time");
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
        self.lock().latency = samples;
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
            samples: s.booked.samples.saturating_sub(s.latency),
        }
    }

    /// Its latency in samples at its rate: the time the samples booked but not heard take to play.
    fn latency(&self) -> Duration {
        Duration::from_secs_f64(self.lock().latency as f64 / f64::from(self.shape.rate.get()))
    }

    fn fault(&self) -> Option<AudioFault> {
        self.lock().fault.clone()
    }
}

/// Buffers a [PacedAudioOut] remembers while they play; the oldest go first.
const PACED_SEGMENTS_MAX: usize = 64;

/// How a [PacedAudioOut] keeps time: when it starts calling back, how much each callback takes, and how long a buffer
/// waits before it is heard.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DevicePace {
    /// Seconds from [AudioOut::start] to the first callback.
    pub start_latency_s: f64,
    /// Samples each callback takes: the device's period.
    pub period: usize,
    /// Seconds from a callback until its buffer's first sample is heard: the sound queued in the device.
    pub delay_s: f64,
    /// Seconds its [AudioOut::latency] says more than the truth: a real device's estimate is off by up to a period.
    pub misreport_s: f64,
}

/// A sound device on a manual wall clock that keeps time as a real one does.
///
/// Its first callback comes [DevicePace::start_latency_s] after it starts, each callback takes a whole
/// [DevicePace::period], and a buffer is heard [DevicePace::delay_s] after its callback, one sample after another at the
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
    next_s: Option<f64>,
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
    heard_from_s: f64,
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
        assert!(pace.period > 0, "a device takes at least a sample a callback");
        assert!(pace.start_latency_s.is_finite(), "the start latency is a time");
        assert!(pace.start_latency_s >= 0.0, "the start latency is a time ahead");
        assert!(pace.delay_s.is_finite(), "the delay is a time");
        assert!(pace.delay_s >= 0.0, "the delay is a time ahead");
        assert!(pace.misreport_s.is_finite(), "the latency's error is a time");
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

    fn period_s(&self) -> f64 {
        self.pace.period as f64 / f64::from(self.shape.rate.get())
    }

    /// Makes every callback due by the clock's time: the samples of sound they took.
    ///
    /// # Panics
    ///
    /// The player's sound reader did not fill the feed within `wait_max`.
    pub fn run(&self) -> usize {
        let now = self.clock.now().get();
        let mut sound = 0;
        loop {
            let (feed, at_s) = {
                let s = self.lock();
                match (&s.feed, s.next_s) {
                    (Some(feed), Some(at_s)) if at_s <= now => (feed.clone(), at_s),
                    _ => return sound,
                }
            };
            sound += self.call_back(&feed, at_s);
        }
    }

    /// One callback at `at_s`: a period from `feed`, heard from `delay_s` later.
    fn call_back(&self, feed: &SoundFeed, at_s: f64) -> usize {
        assert!(feed.wait_for(self.pace.period, self.wait_max), "the sound reader did not fill a period in time");
        let mut out = vec![0.0; self.pace.period * usize::from(self.shape.channels.get())];
        let taken = feed.fill(&mut out);
        let mut s = self.lock();
        if taken.generation != s.taken.generation {
            s.taken = Heard { generation: taken.generation, samples: 0 };
        }
        if s.segments.len() == PACED_SEGMENTS_MAX {
            s.segments.pop_front();
        }
        let segment = PacedSegment {
            heard_from_s: at_s + self.pace.delay_s,
            frame: s.frames,
            generation: taken.generation,
            sound_from: s.taken.samples,
            sound: taken.samples as u64,
        };
        s.segments.push_back(segment);
        s.taken.samples += taken.samples as u64;
        s.next_s = Some(at_s + self.period_s());
        s.frames += self.pace.period as u64;
        s.played.extend_from_slice(&out);
        if s.played.len() > FAKE_KEPT_VALUES_MAX {
            let drop = s.played.len() - FAKE_KEPT_VALUES_MAX;
            s.played.drain(..drop);
            s.dropped += drop;
        }
        taken.samples
    }

    /// Everything it played, silence included, channels interleaved: at most [FAKE_KEPT_VALUES_MAX] values.
    pub fn played(&self) -> Vec<f32> {
        self.lock().played.clone()
    }

    /// The first channel's value heard now, sound or silence; none before the first buffer is heard or once it is no
    /// longer kept.
    pub fn hearing(&self) -> Option<f32> {
        let now = self.clock.now().get();
        let rate = f64::from(self.shape.rate.get());
        let s = self.lock();
        let g = s.segments.iter().rev().find(|g| g.heard_from_s <= now)?;
        let into = (((now - g.heard_from_s) * rate).floor() as u64).min(self.pace.period as u64 - 1);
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
        s.next_s = Some(self.clock.now().get() + self.pace.start_latency_s);
        Ok(())
    }

    fn stop(&self) {
        let mut s = self.lock();
        s.feed = None;
        s.next_s = None;
    }

    fn heard(&self) -> Heard {
        let now = self.clock.now().get();
        let rate = f64::from(self.shape.rate.get());
        let s = self.lock();
        let playing = s.segments.iter().rev().find(|g| g.heard_from_s <= now);
        playing.map_or_else(Heard::default, |g| {
            let into = ((now - g.heard_from_s) * rate).floor() as u64;
            Heard {
                generation: g.generation,
                samples: g.sound_from + into.min(g.sound),
            }
        })
    }

    fn fault(&self) -> Option<AudioFault> {
        self.lock().fault.clone()
    }

    /// From now to the next callback's buffer heard, [DevicePace::misreport_s] off.
    fn latency(&self) -> Duration {
        let now = self.clock.now().get();
        let next = self.lock().next_s;
        let latency_s = next.map_or(0.0, |n| n + self.pace.delay_s - now + self.pace.misreport_s);
        Duration::from_secs_f64(latency_s.max(0.0))
    }
}
