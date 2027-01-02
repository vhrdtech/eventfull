//! A lost sound device opened again: tries on a thread of their own, and play that goes on by the wall clock until the
//! sound of the new device joins it.

use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::thread::JoinHandle;
use std::time::Duration;

use eventfull_sound::SoundShape;
use eventfull_time::{FloatSecs, Tick};
use eventfull_view::Speed;
use exact_units::Millis;

use super::{Player, PlayerError, TimeBase, samples_in, times_up};
use crate::TICKS_PER_SECOND;
use crate::audio::{AudioFault, AudioOut, Fades, Gate, SoundFeed};
use crate::settings::PlayerSettings;
use crate::shared::Shared;

/// Opens a sound device for [Player::reopen_with]: any device, of any rate and channels, or why there is none now.
///
/// It is called on a thread of the player's own, which may wait: one call at a time, and no other before it returned.
pub type OpenAudio = Arc<dyn Fn() -> Result<Arc<dyn AudioOut>, AudioFault> + Send + Sync>;

/// A device that plays, and the feed it takes its sound from.
struct Opened {
    out: Arc<dyn AudioOut>,
    feed: SoundFeed,
}

/// What a try came to, until the player takes it.
#[derive(Default)]
struct Answer {
    answered: Mutex<Option<Result<Opened, AudioFault>>>,
    told: Condvar,
}

impl Answer {
    fn lock(&self) -> MutexGuard<'_, Option<Result<Opened, AudioFault>>> {
        self.answered.lock().expect("the lock of the device's answer is not poisoned")
    }

    /// Stops the device of an answer nobody takes any more.
    fn discard(&self) {
        let answered = self.lock().take();
        if let Some(Ok(opened)) = answered {
            opened.out.stop();
        }
    }
}

/// The device lost before a try, for the thread to let go of first: closing a dead device may take long, and a device
/// may be held by it.
type Lost = Option<Arc<dyn AudioOut>>;

/// The thread that opens devices, and when it is asked next.
pub(super) struct Reopening {
    /// None once dropped: the thread then ends.
    tries: Option<SyncSender<Lost>>,
    answer: Arc<Answer>,
    thread: Option<JoinHandle<()>>,
    /// A try was asked whose answer the player has not taken.
    asked: bool,
    /// The wall clock's time of the last try.
    tried: Option<FloatSecs>,
}

impl Reopening {
    fn start(open: OpenAudio, shared: &Arc<Shared>, settings: PlayerSettings) -> std::io::Result<Self> {
        let (tries, asked) = mpsc::sync_channel(1);
        let answer = Arc::new(Answer::default());
        let job = DeviceJob {
            open,
            answer: Arc::clone(&answer),
            player: Arc::downgrade(shared),
            settings,
        };
        let thread = std::thread::Builder::new()
            .name("eventfull-player-device".to_owned())
            .spawn(move || job.run(&asked))?;
        Ok(Self {
            tries: Some(tries),
            answer,
            thread: Some(thread),
            asked: false,
            tried: None,
        })
    }

    /// How long until the next try, at the wall clock's time `now`.
    fn due_in(&self, now: FloatSecs, retry: FloatSecs) -> FloatSecs {
        let left = self.tried.map_or(0.0, |tried| (retry - (now - tried)).get());
        FloatSecs::of(left.max(0.0))
    }
}

impl Drop for Reopening {
    fn drop(&mut self) {
        self.tries = None;
        // a device may take seconds to open: the thread of a try under way ends by itself, after it stopped that device
        let is_idle = !self.asked || self.answer.lock().is_some();
        self.answer.discard();
        if let Some(thread) = self.thread.take().filter(|_| is_idle) {
            // a panic in it was printed by the panic hook
            thread.join().ok();
        }
    }
}

/// Samples of a generation heard, and the wall clock's time they were first seen heard at.
#[derive(Debug, Clone, Copy)]
pub(super) struct Moved {
    generation: u64,
    heard: u64,
    at: FloatSecs,
}

/// What the device's thread works with.
struct DeviceJob {
    open: OpenAudio,
    answer: Arc<Answer>,
    /// The player it opens for, to wake its host.
    player: Weak<Shared>,
    settings: PlayerSettings,
}

impl DeviceJob {
    fn run(&self, tries: &Receiver<Lost>) {
        while let Ok(lost) = tries.recv() {
            drop(lost);
            let opened = (self.open)().and_then(|out| {
                let feed = feed_of(out.shape(), &self.settings);
                out.start(feed.clone())?;
                Ok(Opened { out, feed })
            });
            *self.answer.lock() = Some(opened);
            self.answer.told.notify_all();
            if let Some(shared) = self.player.upgrade() {
                shared.repaint();
            }
        }
        self.answer.discard();
    }
}

/// `time` as the wall clock counts it.
fn secs(time: Millis<u32>) -> FloatSecs {
    FloatSecs::of(f64::from(time.get()) / 1000.0)
}

/// The feed of a device of `shape`, as `settings` bound it.
pub(super) fn feed_of(shape: SoundShape, settings: &PlayerSettings) -> SoundFeed {
    let fades = Fades {
        hole: samples_in(shape, settings.hole_fade),
        renew: samples_in(shape, settings.renew_fade),
    };
    SoundFeed::new(shape, samples_in(shape, settings.sound_ahead).max(1), fades)
}

impl Player {
    /// Opens the sound device again with `open` whenever it is lost, and one now where the player has none: also one of
    /// another rate or other channels. Without it a lost device stays lost.
    ///
    /// Meanwhile play goes on by the wall clock and [Player::sound_fault] says why there is no sound. The first try comes
    /// at once, each later one [PlayerSettings::device_retry] after the one before, for as long as it takes; they are made
    /// by [Player::update], on a thread of their own. Once a device takes samples its sound comes in at the playhead,
    /// which neither jumps nor stops. Paused, play then starts on the new device.
    ///
    /// A device that takes no samples for [PlayerSettings::device_stall] holds play up no longer: the wall clock goes on, and
    /// its sound joins in the same way once it takes samples again, or it is lost once it says so.
    ///
    /// A player without sound opens no device.
    ///
    /// # Errors
    ///
    /// The thread that opens devices could not start.
    pub fn reopen_with(&mut self, open: OpenAudio) -> Result<(), PlayerError> {
        if self.has_sound {
            self.reopening = Some(Reopening::start(open, &self.shared, self.settings).map_err(PlayerError::Spawn)?);
        }
        Ok(())
    }

    /// How long until [Player::update] tries to open a lost sound device again, by the wall clock: none while the device
    /// plays, while a try is under way (its end repaints), and without [Player::reopen_with]. A paused host repaints after it.
    pub fn reopens_in(&self) -> Option<Duration> {
        let reopening = self.reopening.as_ref().filter(|r| !r.asked && self.lacks_device())?;
        let left = reopening.due_in(self.wall.now(), secs(self.settings.device_retry));
        Some(Duration::try_from_secs_f64(left.get()).unwrap_or(Duration::ZERO))
    }

    /// Waits until no try to open the sound device is under way and the sound that joins play is read ahead, or until `timeout`:
    /// whether both are so; the next [Player::update] takes what came. For tests and offline renders on a manual clock, as
    /// [Player::wait_ready].
    ///
    /// # Panics
    ///
    /// A thread panicked while it answered or held the sound feed.
    pub fn wait_device(&self, timeout: Duration) -> bool {
        if let Some(reopening) = self.reopening.as_ref().filter(|r| r.asked) {
            let (answered, _) = reopening
                .answer
                .told
                .wait_timeout_while(reopening.answer.lock(), timeout, |a| a.is_none())
                .expect("the lock of the device's answer is not poisoned");
            return answered.is_some();
        }
        let joins = self.joining.zip(self.shared.feed());
        joins.is_none_or(|(generation, feed)| feed.wait_half_full(generation, timeout))
    }

    fn lacks_device(&self) -> bool {
        self.out.is_none() || self.fault.is_some()
    }

    /// Lets the device go that failed by `fault`: no sound is ordered from it any more.
    pub(super) fn lose_device(&mut self, fault: AudioFault) {
        self.fault = Some(fault);
        if let Some(out) = &self.out {
            out.stop();
        }
        self.joining = None;
        if let Some(held) = &mut self.held {
            held.sound = None;
        }
        self.quiet();
    }

    /// Looks whether the device failed, also while no sound plays, and opens it again ([Self::reopen_with]).
    pub(super) fn watch_device(&mut self) {
        let fault = self.out.as_ref().filter(|_| self.fault.is_none()).and_then(|out| out.fault());
        if let Some(fault) = fault {
            // on the sound's clock the look at it hands the playhead to the wall
            self.position();
            if self.fault.is_none() {
                self.lose_device(fault);
            }
        }
        if self.reopening.is_some() {
            self.pass_stall();
        }
        let Some(reopening) = &mut self.reopening else { return };
        let answered = reopening.answer.lock().take();
        if let Some(answered) = answered {
            reopening.asked = false;
            match answered {
                Ok(opened) => self.take_device(opened),
                Err(fault) => self.fault = Some(fault),
            }
        }
        self.try_device();
    }

    /// Hands play to the wall clock where the device is the clock and stopped taking samples the feed has; its sound joins again
    /// once it goes on.
    fn pass_stall(&mut self) {
        let t = self.position();
        let (Some(speed), TimeBase::Sound { generation, heard, .. }, Some(feed)) = (self.speed, self.base, self.shared.feed()) else {
            self.moved = None;
            return;
        };
        let p = feed.position();
        let is_dry = p.generation != generation || p.taken >= p.added;
        let now = self.wall.now();
        let moved = self.moved.filter(|m| !is_dry && heard > 0 && m.generation == generation && m.heard == heard);
        let moved = *self.moved.insert(moved.unwrap_or(Moved { generation, heard, at: now }));
        if (now - moved.at).get() >= secs(self.settings.device_stall).get() {
            self.moved = None;
            self.run_clock(speed, t, None);
            self.order_joining(speed, t);
        }
    }

    /// Orders the sound from `t`, for play on the wall clock to be joined by it.
    fn order_joining(&mut self, speed: Speed, t: Tick) {
        self.tell_edge(self.reach.extent());
        self.joining = Some(self.shared.order_sound(Some(t), times_up(speed), Gate::Shut));
    }

    /// Asks the device's thread for a device, where the player lacks one and a try is due.
    fn try_device(&mut self) {
        let (now, retry, lacks) = (self.wall.now(), secs(self.settings.device_retry), self.lacks_device());
        let Some(reopening) = self.reopening.as_mut().filter(|r| lacks && !r.asked) else {
            return;
        };
        if reopening.due_in(now, retry).get() > 0.0 {
            return;
        }
        reopening.tried = Some(now);
        // full or ended it takes no try: neither is the case while none is under way
        reopening.asked = reopening.tries.as_ref().is_some_and(|t| t.try_send(self.out.take()).is_ok());
    }

    /// Plays on `opened` from now: play under way goes on by the wall clock until its sound joins ([Self::join_sound]).
    fn take_device(&mut self, opened: Opened) {
        let t = self.position();
        self.out = Some(opened.out);
        self.fault = None;
        self.shared.give_feed(opened.feed);
        let Some(speed) = self.speed.filter(|&s| self.sound_plays(s)) else {
            return;
        };
        if let Some(held) = self.held {
            self.hold(speed, t);
            if let Some(again) = &mut self.held {
                again.lacked |= held.lacked;
                again.refills = held.refills;
            }
            return;
        }
        self.order_joining(speed, t);
    }

    /// Brings the sound of a device opened anew, or of one that stalled, into play that runs on the wall clock, once the device
    /// takes samples and the feed holds enough.
    ///
    /// The feed's gate is shut meanwhile, and the samples the playhead passes go: the first one the device gets is heard as
    /// the playhead reaches it. A device that is there but takes no samples is never waited for.
    pub(super) fn join_sound(&mut self) {
        let Some(generation) = self.joining else { return };
        let t = self.position();
        let (Some(speed), TimeBase::Wall { .. }) = (self.speed, self.base) else {
            self.joining = None;
            return;
        };
        let (Some(out), Some(feed)) = (self.out.clone(), self.shared.feed()) else {
            return;
        };
        let ahead = out.latency().as_secs_f64() * f64::from(times_up(speed)) * TICKS_PER_SECOND as f64;
        let next = Tick(t.0.saturating_add(ahead.round() as i64));
        let Some(from) = self.shared.pass_sound(generation, next) else {
            // another order since
            self.joining = None;
            return;
        };
        let takes = out.heard().generation == generation;
        let p = feed.position();
        if p.added == 0 && p.ended {
            // the sound is over: the wall clock plays the rest
            self.joining = None;
        } else if takes && p.added == 0 && p.at_edge && !self.stop_edge() {
            // the playhead is nearer to a live extent's end than the device's latency: the sound starts late, as play does there
            self.joining = None;
            self.start_clock(t);
        } else if takes && p.added > 0 && from <= next && feed.is_half_full(generation) {
            self.joining = None;
            feed.open_gate(generation);
            self.run_clock(speed, t, Some((from, generation)));
        }
    }
}
