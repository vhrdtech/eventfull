//! A sound device on a manual clock (feature `test-support`): it takes samples only when told.

use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use eventfull_sound::SoundShape;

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

    fn fault(&self) -> Option<AudioFault> {
        self.lock().fault.clone()
    }
}
