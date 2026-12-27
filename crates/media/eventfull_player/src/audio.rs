//! The sound device seam: [AudioOut] plays what it takes from the player's [SoundFeed], and its position is the
//! player's clock.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

use eventfull_sound::SoundShape;

/// Why a sound device stopped playing: it disappeared, changed or refused the stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioFault {
    /// What the device said.
    pub message: String,
}

impl core::fmt::Display for AudioFault {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "the sound device failed: {}", self.message)
    }
}

impl std::error::Error for AudioFault {}

/// A sound device: it takes samples from a [SoundFeed] as it plays them and says how many of them were heard.
///
/// The player's clock while sound plays is [AudioOut::heard]: the sample heard by now. A device that fails reports it
/// by [AudioOut::fault]; the player then runs on the wall clock.
pub trait AudioOut: Send + Sync {
    /// The device's rate and channels: the sound is resampled to them once, by the reader.
    fn shape(&self) -> SoundShape;

    /// Starts taking samples from `feed`, in [AudioOut::shape], until [AudioOut::stop]. Where the feed has none, the
    /// device plays silence.
    ///
    /// # Errors
    ///
    /// The device could not start.
    fn start(&self, feed: SoundFeed) -> Result<(), AudioFault>;

    /// Stops taking samples and lets go of the feed.
    fn stop(&self);

    /// The feed's sound heard by now, of the generation the device plays now.
    ///
    /// It comes from one record of the device, which holds both what it took ([SoundFeed::fill]'s [Taken]) and when
    /// it plays it: a buffer taken but not yet booked there is not heard. The feed's own count of samples taken runs
    /// ahead of that record while a callback runs, so it is no part of the clock.
    ///
    /// A device's clock may step back (its timestamps jump) or stall: the samples heard then go back or stand still,
    /// and the player holds its playhead until they pass it again.
    fn heard(&self) -> Heard;

    /// Why the device stopped, once it has.
    fn fault(&self) -> Option<AudioFault>;

    /// How long from now until the next sample the device takes from the feed is heard: the sound it took and has
    /// not played yet, as its clock says now. Zero before it played anything.
    ///
    /// Play starts the sound this far ahead of the playhead, so the sound heard first is the playhead's.
    fn latency(&self) -> Duration;
}

/// A buffer a device took by [SoundFeed::fill]: the feed's generation and the samples of sound in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Taken {
    /// The feed's generation the sound is of; a buffer of silence carries the generation it was taken in.
    pub generation: u64,
    /// Samples of sound at the buffer's start; silence after them.
    pub samples: usize,
}

/// The sound a device heard: samples of one generation of its feed, counted from that generation's start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Heard {
    /// The feed's generation of the sound heard last.
    pub generation: u64,
    /// Samples of that generation heard.
    pub samples: u64,
}

/// The sound waiting for the device, filled by the player's sound reader and taken by the device.
///
/// Each start of sound (play, seek, a change of speed) is a new generation: the waiting sound is dropped and the
/// count of samples taken starts again from 0. Clones share the feed.
#[derive(Debug, Clone)]
pub struct SoundFeed {
    inner: Arc<FeedInner>,
}

#[derive(Debug)]
struct FeedInner {
    shape: SoundShape,
    /// Values the feed holds at most.
    room_values: usize,
    /// Samples the sound takes to die away where play waits at a live extent's end, and to come back; 0 for none.
    fade: usize,
    state: Mutex<FeedState>,
    /// Room freed, a new generation or a stop: the reader waits on it.
    room: Condvar,
    /// Samples added or the sound ended: a waiting device waits on it.
    filled: Condvar,
}

#[derive(Debug, Default)]
struct FeedState {
    generation: u64,
    /// Whether the current generation plays sound at all.
    active: bool,
    values: VecDeque<f32>,
    /// Samples taken by the device in this generation.
    taken: u64,
    /// Samples added by the reader in this generation.
    added: u64,
    /// The reader reached the end of the sound in this generation.
    ended: bool,
    /// The reader read up to a live extent's end in this generation and waits for it to move on: the feed holds all
    /// there is until the end moves.
    at_edge: bool,
    /// Whether a hole in the sound is smoothed: the extent is live and play neither wraps nor pauses at the edge.
    smooths: bool,
    smooth: Smooth,
    /// The device gets silence: play waits for bytes ([Gate::Shut]).
    shut: bool,
    stopped: bool,
}

/// How the sound goes over a hole in it, where the device found the feed empty mid-play: it dies away from the last
/// sample and comes back from silence, so neither edge of the hole clicks.
#[derive(Debug, Default)]
struct Smooth {
    /// The last sample given to the device before the hole, a value a channel.
    last: Vec<f32>,
    /// Samples the last one still dies away for.
    tail: usize,
    /// Samples the sound still comes back for.
    rise: usize,
    /// The device plays the hole now.
    in_hole: bool,
}

impl Smooth {
    /// A new generation's sound: no hole yet.
    fn reset(&mut self) {
        self.last.clear();
        self.tail = 0;
        self.rise = 0;
        self.in_hole = false;
    }

    /// Smooths `out`, whose first `sound` samples of `channels` are the feed's and the rest silence, over `fade` samples.
    /// `hole` says whether that silence is one; without it, sound that ended stays as it is.
    fn apply(&mut self, out: &mut [f32], channels: usize, (sound, hole): (usize, bool), fade: usize) {
        let level = |left: usize| left as f32 / fade.max(1) as f32;
        for (k, frame) in out.chunks_exact_mut(channels).enumerate() {
            let is_sound = k < sound;
            if is_sound && self.in_hole {
                self.in_hole = false;
                self.rise = fade;
            } else if !is_sound && hole && !self.in_hole && !self.last.is_empty() {
                self.in_hole = true;
                self.tail = fade;
            }
            if is_sound && self.rise > 0 {
                let up = 1.0 - level(self.rise);
                for v in frame.iter_mut() {
                    *v *= up;
                }
                self.rise -= 1;
            }
            if self.tail > 0 {
                self.tail -= 1;
                let down = level(self.tail);
                frame.iter_mut().zip(&self.last).for_each(|(v, last)| *v += last * down);
            }
            // what the device heard last is where the next hole starts from
            if is_sound && self.tail == 0 {
                self.last.clear();
                self.last.extend_from_slice(frame);
            }
        }
    }
}

/// Whether a feed gives the device the sound of a new generation at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Gate {
    /// As soon as the reader adds it.
    Open,
    /// Once [SoundFeed::open_gate] says so: play waits for bytes of another PC, and the reader fills the feed meanwhile.
    Shut,
}

/// The feed's state for the player's clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FeedPosition {
    pub(crate) generation: u64,
    pub(crate) taken: u64,
    pub(crate) added: u64,
    pub(crate) ended: bool,
    /// The reader waits at the edge: until it moves, nothing more is added.
    pub(crate) at_edge: bool,
}

impl SoundFeed {
    pub(crate) fn new(shape: SoundShape, room_samples: usize, fade: usize) -> Self {
        let room_values = room_samples.max(1) * usize::from(shape.channels.get());
        let inner = FeedInner {
            shape,
            room_values,
            fade,
            state: Mutex::new(FeedState::default()),
            room: Condvar::new(),
            filled: Condvar::new(),
        };
        Self { inner: Arc::new(inner) }
    }

    /// The rate and channels of its samples.
    pub fn shape(&self) -> SoundShape {
        self.inner.shape
    }

    fn lock(&self) -> MutexGuard<'_, FeedState> {
        self.inner.state.lock().expect("the sound feed's lock is not poisoned")
    }

    /// Fills `out` with the next samples, channels interleaved, and silence after them: the samples of sound
    /// written and their generation, the rest of `out` zero.
    ///
    /// Where play waits at a live extent's end, the last sample dies away into that silence and the sound comes back
    /// from it over [HOLE_FADE](crate::HOLE_FADE), so the wait does not click; [Taken] counts none of the fade.
    ///
    /// A device calls it from its own thread as it plays and books the [Taken] with the time it plays it:
    /// [AudioOut::heard] counts from there.
    pub fn fill(&self, out: &mut [f32]) -> Taken {
        let channels = usize::from(self.inner.shape.channels.get());
        let mut s = self.lock();
        let whole = out.len() / channels * channels;
        let n = if s.shut { 0 } else { whole.min(s.values.len()) };
        for (o, v) in out.iter_mut().zip(s.values.drain(..n)) {
            *o = v;
        }
        out.iter_mut().skip(n).for_each(|o| *o = 0.0);
        let samples = n / channels;
        s.taken += samples as u64;
        let generation = s.generation;
        if self.inner.fade > 0 && s.smooths {
            let hole = s.active && !s.ended;
            s.smooth.apply(out, channels, (samples, hole), self.inner.fade);
        }
        drop(s);
        if n > 0 {
            self.inner.room.notify_all();
        }
        Taken { generation, samples }
    }

    /// Samples the feed holds now, without waiting; a device that takes all of them still plays silence after.
    pub fn available(&self) -> usize {
        self.lock().values.len() / usize::from(self.inner.shape.channels.get())
    }

    /// Waits until the feed holds `samples` or holds all there is of this generation's sound, up to a live extent's
    /// end or to the sound's end, or until `timeout`: whether it holds them. A device on a manual clock calls it before
    /// taking, so a test does not race the reader.
    #[cfg_attr(not(feature = "fakes"), expect(dead_code, reason = "only FakeAudioOut waits for the reader"))]
    pub(crate) fn wait_for(&self, samples: usize, timeout: Duration) -> bool {
        let channels = usize::from(self.inner.shape.channels.get());
        let want = samples.saturating_mul(channels).min(self.inner.room_values);
        let all = |s: &FeedState| !s.active || s.ended || s.at_edge || s.stopped || s.shut || s.values.len() >= want;
        let s = self.lock();
        let (s, _) = self
            .inner
            .filled
            .wait_timeout_while(s, timeout, |s| !all(s))
            .expect("the sound feed's lock is not poisoned");
        all(&s)
    }

    /// Starts generation `generation`, dropping the waiting sound; `active` when it plays sound. Behind a shut `gate` the
    /// sound heard last dies away into the wait.
    pub(crate) fn restart(&self, generation: u64, active: bool, gate: Gate) {
        let mut s = self.lock();
        s.generation = generation;
        s.active = active;
        s.values.clear();
        s.taken = 0;
        s.added = 0;
        s.ended = false;
        s.at_edge = false;
        s.shut = gate == Gate::Shut;
        if !s.shut {
            s.smooth.reset();
        }
        drop(s);
        self.inner.room.notify_all();
        self.inner.filled.notify_all();
    }

    /// Adds `values` to generation `generation`, waiting for room: false when the generation changed or the feed
    /// stopped, so the reader drops the rest.
    pub(crate) fn push(&self, generation: u64, mut values: &[f32]) -> bool {
        let channels = usize::from(self.inner.shape.channels.get());
        let mut s = self.lock();
        while !values.is_empty() {
            s = self
                .inner
                .room
                .wait_while(s, |s| !s.stopped && s.generation == generation && s.values.len() >= self.inner.room_values)
                .expect("the sound feed's lock is not poisoned");
            if s.stopped || s.generation != generation {
                return false;
            }
            let room = (self.inner.room_values - s.values.len()) / channels * channels;
            let n = room.max(channels).min(values.len());
            let (now, rest) = values.split_at(n);
            s.values.extend(now);
            s.added += (n / channels) as u64;
            values = rest;
            self.inner.filled.notify_all();
        }
        true
    }

    /// Gives the device the sound of generation `generation` from now.
    pub(crate) fn open_gate(&self, generation: u64) {
        let mut s = self.lock();
        if s.generation == generation {
            s.shut = false;
        }
    }

    /// Whether the feed holds half of what it may of generation `generation`, or all there is; true for another
    /// generation, which nobody waits for.
    pub(crate) fn is_half_full(&self, generation: u64) -> bool {
        let s = self.lock();
        s.generation != generation || s.ended || s.at_edge || s.stopped || s.values.len() >= self.inner.room_values / 2
    }

    /// Marks the end of generation `generation`'s sound.
    pub(crate) fn end(&self, generation: u64) {
        let mut s = self.lock();
        if s.generation == generation {
            s.ended = true;
        }
        drop(s);
        self.inner.filled.notify_all();
    }

    /// Marks that generation `generation`'s reader read up to the live extent's end and waits for it to move on.
    pub(crate) fn wait_at_edge(&self, generation: u64) {
        let mut s = self.lock();
        if s.generation == generation {
            s.at_edge = true;
        }
        drop(s);
        self.inner.filled.notify_all();
    }

    /// Whether holes in the sound are smoothed from now: at a live extent's end, not where play wraps or pauses.
    pub(crate) fn set_smooths(&self, smooths: bool) {
        self.lock().smooths = smooths;
    }

    /// The live extent's end moved: the reader reads on, so the feed no longer holds all there is.
    pub(crate) fn edge_moved(&self) {
        self.lock().at_edge = false;
    }

    /// Stops the feed for good: a waiting reader or device returns.
    pub(crate) fn stop(&self) {
        self.lock().stopped = true;
        self.inner.room.notify_all();
        self.inner.filled.notify_all();
    }

    pub(crate) fn position(&self) -> FeedPosition {
        let s = self.lock();
        FeedPosition {
            generation: s.generation,
            taken: s.taken,
            added: s.added,
            ended: s.ended,
            at_edge: s.at_edge,
        }
    }
}
