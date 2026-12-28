//! The sound device seam: [AudioOut] plays what it takes from the player's [SoundFeed], and its position is the
//! player's clock.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

use eventfull_sound::SoundShape;

use crate::renew::{Reading, RenewalState, Renewals, cross};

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
/// by [AudioOut::fault]; the player then runs on the wall clock, and opens another where the host says how
/// ([Player::reopen_with](crate::Player::reopen_with)).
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
    /// Samples of sound at the buffer's start; silence after them. Silence in place of sound that is late counts as sound
    /// ([SoundFeed::fill]).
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
    fades: Fades,
    state: Mutex<FeedState>,
    /// Room freed, a new generation or a stop: the reader waits on it.
    room: Condvar,
    /// Samples added or the sound ended: a waiting device waits on it.
    filled: Condvar,
}

/// The feed's fades, in samples; 0 for none.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Fades {
    /// The sound dies away for so long where play waits at a live extent's end, and comes back for so long.
    pub(crate) hole: usize,
    /// The new sound takes over from the old for so long in a renewal.
    pub(crate) renew: usize,
}

#[derive(Debug, Default)]
struct FeedState {
    generation: u64,
    /// Whether the current generation plays sound at all.
    active: bool,
    values: VecDeque<f32>,
    /// Samples taken by the device in this generation, with the silence that stood for sound while a renewal was late: the
    /// number of the next sample it takes, which is the front of `values`.
    ///
    /// The samples added are never counted on their own: they are these and those of `values`. So silence that counts keeps
    /// the two together, and with them the device's count ([Taken]), the clock and the end of the sound.
    taken: u64,
    /// Samples of the generation before the reader's edge: silence stands for no sound past it. None without an edge.
    edge: Option<u64>,
    /// Samples the reader gives next that the device passed already: it reached an edge behind the device.
    skip: u64,
    renewals: Renewals,
    /// The last renewal failed: the sound that plays ends in mid-play, so it dies away.
    cut: bool,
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
            } else if !is_sound && !hole && self.tail == 0 {
                // silence was heard since: a hole that begins later has nothing to die away from
                self.last.clear();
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

impl FeedState {
    /// Whether the reader goes on with `reading`; `room` samples is what the feed holds at most.
    fn serves(&self, reading: Reading, room: u64) -> bool {
        !self.stopped && self.generation == reading.generation && self.renewals.serves(reading.renewal, self.taken, room)
    }

    /// Whether the feed plays the sound of `reading` and no later one is asked.
    fn is_current(&self, reading: Reading) -> bool {
        self.generation == reading.generation && self.renewals.is_current(reading.renewal)
    }

    /// Whether silence the device gets now is a hole in the sound, to be smoothed.
    fn is_hole(&self) -> bool {
        self.cut || (self.active && !self.ended && (self.smooths || self.renewals.under_way()))
    }

    /// Samples of `silent` ones given to the device that stand for sound: while a renewal is late the playhead goes on. Not
    /// before the generation's first sample, nor past the edge, where play stands.
    fn counted(&self, silent: usize) -> usize {
        if !self.active || self.shut || self.taken == 0 || !self.renewals.under_way() {
            return 0;
        }
        let left = self.edge.map_or(u64::MAX, |e| e.saturating_sub(self.taken));
        silent.min(usize::try_from(left).unwrap_or(usize::MAX))
    }

    /// Adds the next of `values` to the sound that plays, `room_values` at most in it: the rest.
    fn add<'v>(&mut self, values: &'v [f32], (channels, room_values): (usize, usize)) -> &'v [f32] {
        let passed = usize::try_from(self.skip).unwrap_or(usize::MAX).min(values.len() / channels);
        self.skip -= passed as u64;
        let (_, values) = values.split_at(passed * channels);
        let room = room_values.saturating_sub(self.values.len()) / channels * channels;
        let (now, rest) = values.split_at(room.max(channels).min(values.len()));
        self.values.extend(now);
        rest
    }

    /// The new sound takes over at the next sample the device takes: it fades in over `fade` samples while the old fades out.
    /// With `ends` it is all there is of it.
    ///
    /// Where nothing of the old is heard, before the device took any or in a hole, it takes the place outright; the hole's
    /// own fade brings it in.
    fn take_over(&mut self, (channels, fade): (usize, usize), ends: bool) {
        let Some(next) = self.renewals.take_over() else { return };
        let new = &mut self.renewals.values;
        let crosses = self.taken > 0 && !self.smooth.in_hole;
        if ends && crosses {
            // a sound that is over fades to silence
            let len = self.values.len().min(fade.saturating_mul(channels));
            if new.len() < len {
                new.resize(len, 0.0);
            }
        }
        // at an edge without a sample left before it, the old sound plays up to it
        if ends || !new.is_empty() {
            if crosses {
                cross(&self.values, &self.smooth.last, new, (channels, fade));
            }
            std::mem::swap(&mut self.values, new);
            new.clear();
        }
        self.skip = (self.taken + (self.values.len() / channels) as u64).saturating_sub(next);
    }
}

impl SoundFeed {
    pub(crate) fn new(shape: SoundShape, room_samples: usize, fades: Fades) -> Self {
        let room_values = room_samples.max(1) * usize::from(shape.channels.get());
        let mut state = FeedState::default();
        // the device's thread copies into it, so it is made here
        state.smooth.last.reserve_exact(usize::from(shape.channels.get()));
        let inner = FeedInner {
            shape,
            room_values,
            fades,
            state: Mutex::new(state),
            room: Condvar::new(),
            filled: Condvar::new(),
        };
        Self { inner: Arc::new(inner) }
    }

    /// The rate and channels of its samples.
    pub fn shape(&self) -> SoundShape {
        self.inner.shape
    }

    fn channels(&self) -> usize {
        usize::from(self.inner.shape.channels.get())
    }

    /// Samples the feed holds at most.
    fn room_samples(&self) -> u64 {
        (self.inner.room_values / self.channels()) as u64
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
    /// While a renewal of the sound is late ([RenewalState::Late]) the same silence stands for the sound missing: [Taken]
    /// counts it, so the playhead goes on.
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
        let heard = n / channels;
        s.taken += heard as u64;
        let generation = s.generation;
        if self.inner.fades.hole > 0 {
            let hole = s.is_hole();
            s.smooth.apply(out, channels, (heard, hole), self.inner.fades.hole);
        }
        let silent = s.counted(whole / channels - heard);
        s.taken += silent as u64;
        let taken = s.taken;
        s.renewals.pass(taken, channels);
        let samples = heard + silent;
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
    /// sound heard last dies away into the wait. `edge` is the samples before the reader's edge, none without one.
    pub(crate) fn restart(&self, generation: u64, active: bool, gate: Gate, edge: Option<u64>) {
        let mut s = self.lock();
        s.generation = generation;
        s.active = active;
        s.values.clear();
        s.taken = 0;
        s.edge = edge;
        s.skip = 0;
        s.renewals.reset();
        // a sound cut off goes on dying away once nothing plays
        s.cut &= !active;
        s.ended = false;
        s.at_edge = false;
        s.shut = gate == Gate::Shut;
        if !s.shut && !s.cut {
            s.smooth.reset();
        }
        drop(s);
        self.inner.room.notify_all();
        self.inner.filled.notify_all();
    }

    /// Asks for `renewal` of generation `generation`'s sound: whether the reader reads what nobody wants any more, so a read
    /// that waits ends.
    ///
    /// The generation's sound is not over any more, whatever its old source said: the new one says so.
    pub(crate) fn renew(&self, generation: u64, renewal: u64) -> bool {
        let mut s = self.lock();
        if s.generation != generation {
            return false;
        }
        let drops = !s.renewals.in_time(s.taken, self.room_samples());
        s.renewals.ask(renewal);
        s.ended = false;
        s.at_edge = false;
        s.cut = false;
        drop(s);
        self.inner.room.notify_all();
        drops
    }

    /// The reader begins `reading`: the number of the first sample it gives, for a renewal the next one the device takes.
    pub(crate) fn begin(&self, reading: Reading) -> u64 {
        let mut s = self.lock();
        if reading.renewal == 0 || s.generation != reading.generation {
            return 0;
        }
        let taken = s.taken;
        s.renewals.begin(reading.renewal, taken);
        taken
    }

    /// Whether the reader goes on with `reading`: false after a newer order, a later renewal that goes first, or a stop.
    pub(crate) fn serves(&self, reading: Reading) -> bool {
        self.lock().serves(reading, self.room_samples())
    }

    /// Where the renewal of generation `generation`'s sound stands; none while none is under way.
    pub(crate) fn renewal(&self, generation: u64) -> Option<RenewalState> {
        let s = self.lock();
        (s.generation == generation && s.active && s.renewals.under_way()).then_some(if s.taken > 0 && s.values.is_empty() {
            RenewalState::Late
        } else {
            RenewalState::Waiting
        })
    }

    /// Waits until no renewal is under way, or until `timeout`: whether none is.
    pub(crate) fn wait_renewed(&self, timeout: Duration) -> bool {
        let is_under_way = |s: &FeedState| s.active && !s.stopped && s.renewals.under_way();
        let (s, _) = self
            .inner
            .filled
            .wait_timeout_while(self.lock(), timeout, |s| is_under_way(s))
            .expect("the sound feed's lock is not poisoned");
        !is_under_way(&s)
    }

    /// Adds `values` to the sound of `reading`, waiting for room: false when the reader drops the rest ([Self::serves]).
    ///
    /// The sound of a renewal waits beside the old one until it holds its fade and half of what the feed may hold, then it
    /// takes over.
    pub(crate) fn push(&self, reading: Reading, mut values: &[f32]) -> bool {
        let channels = self.channels();
        let (room_values, room) = (self.inner.room_values, self.room_samples());
        let fade = self.inner.fades.renew;
        let ready = fade.saturating_mul(channels).saturating_add(room_values / 2).min(room_values);
        let mut s = self.lock();
        while !values.is_empty() {
            s = self
                .inner
                .room
                .wait_while(s, |s| {
                    s.serves(reading, room) && !s.renewals.is_coming(reading.renewal) && s.values.len() >= room_values
                })
                .expect("the sound feed's lock is not poisoned");
            if !s.serves(reading, room) {
                return false;
            }
            if s.renewals.is_coming(reading.renewal) {
                let taken = s.taken;
                values = s.renewals.add(values, taken, (channels, room_values));
                if s.renewals.values.len() >= ready {
                    s.take_over((channels, fade), false);
                }
            } else {
                values = s.add(values, (channels, room_values));
            }
            self.inner.filled.notify_all();
        }
        true
    }

    /// Drops up to `samples` samples of generation `generation` behind its shut gate, before the device took any: how many. The
    /// next one is then the generation's first.
    pub(crate) fn pass(&self, generation: u64, samples: u64) -> u64 {
        let channels = self.channels();
        let mut s = self.lock();
        if s.generation != generation || !s.shut {
            return 0;
        }
        let held = s.values.len() / channels;
        let n = usize::try_from(samples).unwrap_or(usize::MAX).min(held);
        s.values.drain(..n * channels);
        s.edge = s.edge.map(|e| e.saturating_sub(n as u64));
        drop(s);
        if n > 0 {
            self.inner.room.notify_all();
        }
        n as u64
    }

    /// Gives the device the sound of generation `generation` from now.
    pub(crate) fn open_gate(&self, generation: u64) {
        let mut s = self.lock();
        if s.generation == generation {
            s.shut = false;
        }
    }

    /// Whether the feed holds half of what it may of generation `generation`, or all there is, and no renewal is under way;
    /// true for another generation, which nobody waits for.
    pub(crate) fn is_half_full(&self, generation: u64) -> bool {
        self.has_half(&self.lock(), generation)
    }

    fn has_half(&self, s: &FeedState, generation: u64) -> bool {
        let is_filled = s.ended || s.at_edge || s.values.len() >= self.inner.room_values / 2;
        s.generation != generation || s.stopped || (is_filled && !s.renewals.under_way())
    }

    /// Waits until [Self::is_half_full] says so of generation `generation`, or until `timeout`: whether it does.
    pub(crate) fn wait_half_full(&self, generation: u64, timeout: Duration) -> bool {
        let (s, _) = self
            .inner
            .filled
            .wait_timeout_while(self.lock(), timeout, |s| !self.has_half(s, generation))
            .expect("the sound feed's lock is not poisoned");
        self.has_half(&s, generation)
    }

    /// Marks the end of the sound of `reading`: a renewal takes over with what it has.
    pub(crate) fn end(&self, reading: Reading) {
        let mut s = self.whole(reading, true);
        s.ended |= s.is_current(reading);
        drop(s);
        self.inner.filled.notify_all();
    }

    /// Marks that the source of `reading` failed. The sound given so far plays out; a renewal that did not take over leaves
    /// the old sound, which then dies away.
    pub(crate) fn fail(&self, reading: Reading) {
        let mut s = self.lock();
        if s.generation == reading.generation && s.renewals.is_coming(reading.renewal) {
            s.renewals.give_up();
            s.cut = true;
        }
        s.ended |= s.is_current(reading);
        drop(s);
        self.inner.filled.notify_all();
    }

    /// Marks that the reader of `reading` read up to the live extent's end and waits for it to move on: a renewal takes over
    /// with what it has.
    pub(crate) fn wait_at_edge(&self, reading: Reading) {
        let mut s = self.whole(reading, false);
        s.at_edge |= s.is_current(reading);
        drop(s);
        self.inner.filled.notify_all();
    }

    /// The feed's state once the renewal of `reading`, if it is the one read, took over with all there is of it.
    fn whole(&self, reading: Reading, ends: bool) -> MutexGuard<'_, FeedState> {
        let mut s = self.lock();
        if s.generation == reading.generation && s.renewals.is_coming(reading.renewal) {
            s.take_over((self.channels(), self.inner.fades.renew), ends);
        }
        s
    }

    /// Whether holes in the sound are smoothed from now: at a live extent's end, not where play wraps or pauses.
    pub(crate) fn set_smooths(&self, smooths: bool) {
        self.lock().smooths = smooths;
    }

    /// The live extent's end moved, `edge` samples of the generation before it, none without an end: the reader reads on, so
    /// the feed no longer holds all there is.
    pub(crate) fn edge_moved(&self, edge: Option<u64>) {
        let mut s = self.lock();
        s.at_edge = false;
        s.edge = edge;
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
            added: s.taken + (s.values.len() / self.channels()) as u64,
            ended: s.ended,
            at_edge: s.at_edge,
        }
    }
}
