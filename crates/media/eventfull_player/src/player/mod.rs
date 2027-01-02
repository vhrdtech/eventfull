//! The player: its clock, the orders it gives its readers, and the frame on screen.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};
use std::task::Poll;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use eventfull_picture::VideoRead;
use eventfull_sound::{SoundRead, SoundShape};
use eventfull_store::{Missed, ReadWait, StoreFiles};
use eventfull_time::{ClockKey, FloatSecs, Moment, Ratio64, Tick, TickSpan, Ticks};
use eventfull_view::{PlayClock, PlaySource, SlowPlay, Speed, ViewState, WindowError};
use exact_units::Millis;
use logweaver_marks::Pulled;

use crate::TICKS_PER_SECOND;
use crate::audio::{AudioFault, AudioOut, Gate, Heard};
use crate::away::Away;
use crate::extent::{Extent, ExtentSource};
use crate::frames::PlayerFrames;
use eventfull_picture::FrameIndex;

use crate::index::{extent_held, extent_known, extent_of, fixed_rate_of};
use crate::readers::{PictureJob, picture_thread, sound_thread, thumbs_thread};
use crate::renew::{RenewalState, Renewed};
use crate::settings::PlayerSettings;
use crate::shared::{OnScreen, Pace, PictureOrder, Pictures, ReaderFault, Repaint, Shared};

mod device;

pub use device::OpenAudio;

/// What a player is made of: its video, its sound, its sound device, its clocks, its extent and its limits.
///
/// A player with sound only has no video: `PlayerInput::<NoVideo, _>` with `video: None`, and an extent source.
/// A player with video only names its sound type and has `sound: None`.
pub struct PlayerInput<V, S> {
    /// The video and its readers; none for sound only.
    pub video: Option<VideoInput<V>>,
    /// The sound reader's source; none for a video without sound.
    ///
    /// A host that makes its sound (from a run's tracks) implements [SoundRead] itself: the sound of a span at the
    /// device's shape, read on in order from a seek. The player reads it only within the extent while the extent is
    /// live, so a source of a run being written is never asked past the run's live edge.
    pub sound: Option<S>,
    /// The sound device; none to play without sound on the wall clock, until [Player::reopen_with] opens one.
    pub out: Option<Arc<dyn AudioOut>>,
    /// The wall clock: the clock while no sound plays (paused sound, muted, backward).
    pub wall: Arc<dyn PlayClock>,
    /// The view's reference clock the media's ticks count: a single asset's media clock is the run's clock.
    pub clock: ClockKey,
    /// The extent the playhead stays within: a run's span, growing while the run is written; none for the video's
    /// frame index. A player without video needs one.
    pub extent: Option<Arc<dyn ExtentSource>>,
    /// Its limits.
    pub settings: PlayerSettings,
    /// Called from a reader thread when a picture arrives, so a host repaints (egui's `request_repaint`).
    pub repaint: Option<Repaint>,
}

/// A player's video: the picture reader's source and what goes with it.
pub struct VideoInput<V> {
    /// The picture reader's source.
    pub video: V,
    /// The thumbnail reader's source: a second reader of the same video; none for no thumbnails.
    pub thumbs: Option<V>,
    /// The frame index; none for the fixed rate the video's info gives.
    pub index: Option<Arc<dyn FrameIndex>>,
    /// The fast video, shown above [PlayerSettings::fast_above]; none to show the video's keyframes there. A fast video
    /// that comes later is given with [Player::give_fast].
    pub fast: Option<FastVideo<V>>,
}

/// A second, lighter video of the same picture on the same clock: a proxy at a low frame rate.
///
/// Above [PlayerSettings::fast_above] the player shows every frame of it where it covers the playhead, so fast play
/// moves on evenly where the video alone shows one keyframe per stride.
///
/// Each of its pictures stands for the video's frames its own frame spans ([OnScreen::last]). Past its frames the
/// player shows the video's keyframes; at 1 and 2 times, paused and on a seek it shows the video.
pub struct FastVideo<V> {
    /// Its reader.
    pub video: V,
    /// Its frame index, on the video's clock.
    pub index: Arc<dyn FrameIndex>,
}

/// Why a player could not be made.
#[derive(Debug)]
pub enum PlayerError {
    /// No index was given and the video's info has no rate or no length.
    NoIndex,
    /// The index holds no frame.
    NoFrames,
    /// Neither a video nor an extent source was given: the player has no extent.
    NoExtent,
    /// A fast video was given to a player without video.
    NoVideo,
    /// A setting that bounds a queue is 0.
    Setting(&'static str),
    /// A reader thread could not start.
    Spawn(std::io::Error),
}

impl core::fmt::Display for PlayerError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::NoIndex => f.write_str("the video gives no frame rate or length and no frame index was given"),
            Self::NoFrames => f.write_str("the frame index holds no frame"),
            Self::NoExtent => f.write_str("a player without video needs an extent source"),
            Self::NoVideo => f.write_str("a fast video needs a player with video"),
            Self::Setting(name) => write!(f, "the player's setting {name} is 0"),
            Self::Spawn(e) => write!(f, "a reader thread could not start: {e}"),
        }
    }
}

impl std::error::Error for PlayerError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Spawn(e) => Some(e),
            _ => None,
        }
    }
}

/// Where the clock's time comes from now.
#[derive(Debug, Clone, Copy)]
enum TimeBase {
    /// Stopped at a tick: paused.
    Still(Tick),
    /// The sound heard since `from`, of the feed's generation `generation`, played `times` real time: `heard`
    /// samples at the furthest, each standing for `times` samples of the source. `join` carries the playhead over
    /// from the wall to the sound.
    Sound {
        from: Tick,
        generation: u64,
        heard: u64,
        times: u8,
        join: Join,
    },
    /// The wall clock times `speed` since its time `wall` at `from`.
    Wall { from: Moment, wall: FloatSecs, speed: Speed },
}

/// How the playhead goes over from the wall clock to the sound heard once play starts on the sound.
///
/// The sound starts the device's latency ahead of the playhead, so its first sample is heard when the wall clock
/// reaches it. Until then the wall moves the playhead. The device's estimate is off by up to a period: the gap left
/// when the sound is first heard closes at [JOIN_SLEW] of the time played, so the playhead never steps.
#[derive(Debug, Clone, Copy)]
enum Join {
    /// None of the sound is heard yet: the wall moves the playhead from `from` at its time `wall`.
    Wall { from: Tick, wall: FloatSecs },
    /// The playhead `at` is the sound heard less `ticks`, closed by the wall's time `wall`.
    Closing { at: Tick, ticks: i64, wall: FloatSecs },
    /// The playhead is the sound heard.
    Joined,
}

/// Play that stands until its readers have read enough ahead: over files of another PC (TL-379), and over a live extent with
/// [PlayerSettings::live_refill].
#[derive(Debug, Clone, Copy)]
struct Held {
    /// The sound ordered behind a shut gate: its first tick and the feed's generation; none where none plays.
    sound: Option<(Tick, u64)>,
    /// A reader lacked bytes while play stood: said until play goes on, so the word does not blink.
    lacked: bool,
    /// Play ran dry at a live extent's end: it stands until [PlayerSettings::live_refill] is ahead.
    refills: bool,
}

/// A stretch dropped under the playhead.
#[derive(Debug, Clone, Copy)]
struct Lost {
    /// From where the playhead stood to where it went.
    span: TickSpan,
    /// The playhead stands, paused, at the first tick held, and goes along with it.
    stands: bool,
}

/// A scrub's exact frame, waiting for the playhead to stand still.
#[derive(Debug, Clone, Copy)]
struct Settle {
    /// Where the scrub put the playhead.
    at: Tick,
    /// The wall clock's time of the scrub.
    since: FloatSecs,
}

/// What the picture readers decode, as the player last ordered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// The frame at a tick: paused after a seek, a scrub or fast play.
    Exact,
    /// Frames as they play.
    Play { reverse: bool, pace: Pace },
}

/// Where a player's extent comes from.
enum Reach {
    /// The host's extent source.
    Host(Arc<dyn ExtentSource>),
    /// The video's frame index; `opened` is the extent when the player was made, the extent while the index answers
    /// none.
    Index { index: Arc<dyn FrameIndex>, opened: TickSpan },
}

/// A media player: readers on threads, the sound device or the wall clock as its clock, seek, scrub and speed.
///
/// The host calls [Player::update] (or [Player::drive] with a view) once a frame: it reads the clock and takes the
/// frame on screen at it from the picture queue. Dropping the player stops and joins every reader thread.
pub struct Player {
    shared: Arc<Shared>,
    threads: Vec<JoinHandle<()>>,
    out: Option<Arc<dyn AudioOut>>,
    wall: Arc<dyn PlayClock>,
    /// The video's frame index; none without video.
    index: Option<Arc<dyn FrameIndex>>,
    /// The fast video's index, once one is given.
    fast: Option<Arc<dyn FrameIndex>>,
    reach: Reach,
    settings: PlayerSettings,
    clock: ClockKey,
    size: [u32; 2],
    has_sound: bool,
    speed: Option<Speed>,
    /// The exact place of the playhead as last read, between two ticks below real time (TL-397).
    exact: Moment,
    muted: bool,
    base: TimeBase,
    mode: Mode,
    shown: Option<OnScreen>,
    /// Play was ordered anew and none of its frames has shown yet: the frame on screen may be another order's.
    renewed: bool,
    fault: Option<AudioFault>,
    /// Opens a lost device again; none leaves it lost.
    reopening: Option<device::Reopening>,
    /// The feed's generation whose sound joins play under way on a device opened anew.
    joining: Option<u64>,
    /// The sound heard at the look that saw it move last.
    moved: Option<device::Moved>,
    /// The playhead the player last put into a view.
    driven: Option<Tick>,
    /// The last scrub while paused, whose exact frame is not ordered yet.
    settle: Option<Settle>,
    /// The span play loops over (TL-212); none: play runs on to the extent's ends.
    looped: Option<TickSpan>,
    /// Where play pauses short of the extent's ends (TL-359).
    until: Option<Tick>,
    /// Play stands at [TimeBase::Still] while its readers read ahead.
    held: Option<Held>,
    /// The stretch dropped under the playhead last, until a seek.
    lost: Option<Lost>,
    /// The queue lengths as gauges, while the player lives.
    _gauges: [Pulled; 3],
}

impl Player {
    /// Starts the readers, paused at the extent's start: the first frame of a video.
    ///
    /// # Errors
    ///
    /// No index, an empty index, neither video nor extent source, a setting of 0, or a thread that could not start.
    pub fn new<V, S>(input: PlayerInput<V, S>) -> Result<Self, PlayerError>
    where
        V: VideoRead + Send + 'static,
        S: SoundRead + Send + 'static,
    {
        Self::made(input, None)
    }

    /// [Self::new] for sources that read `files`, the store's ([StoreOptions::files](eventfull_store::StoreOptions::files)):
    /// where they are another PC's, play waits for their bytes and goes on by itself (TL-379), see [Self::waiting].
    ///
    /// Make it on a thread that may wait: it reads the ends of the video's index.
    ///
    /// # Errors
    ///
    /// As [Self::new].
    pub fn over<V, S>(input: PlayerInput<V, S>, files: &Arc<dyn StoreFiles>) -> Result<Self, PlayerError>
    where
        V: VideoRead + Send + 'static,
        S: SoundRead + Send + 'static,
    {
        let away = Away::over(Arc::clone(files), input.repaint.clone());
        Self::made(input, away)
    }

    fn made<V, S>(input: PlayerInput<V, S>, away: Option<Away>) -> Result<Self, PlayerError>
    where
        V: VideoRead + Send + 'static,
        S: SoundRead + Send + 'static,
    {
        let PlayerInput { video, sound, out, wall, clock, extent, settings, repaint } = input;
        check(&settings)?;
        let info = video.as_ref().map(|v| *v.video.info());
        let index: Option<Arc<dyn FrameIndex>> = match (video.as_ref().and_then(|v| v.index.clone()), info) {
            (Some(i), _) => Some(i),
            (None, Some(info)) => Some(Arc::new(fixed_rate_of(&info).ok_or(PlayerError::NoIndex)?)),
            (None, None) => None,
        };
        let reach = match (extent, &index) {
            (Some(e), _) => Reach::Host(e),
            (None, Some(i)) => Reach::Index {
                index: Arc::clone(i),
                opened: extent_of(&**i).ok_or(PlayerError::NoFrames)?,
            },
            (None, None) => return Err(PlayerError::NoExtent),
        };
        let extent = reach.extent();
        let has_sound = sound.is_some();
        let out = out.filter(|_| has_sound);
        let feed = out.as_ref().map(|o| device::feed_of(o.shape(), &settings));
        let shared = Arc::new(Shared::new(feed.clone(), repaint, away));
        tell_arrivals(&shared);
        shared.set_edge(extent.live.then_some(extent.span.end()), extent.live);
        let mut player = Self {
            shared: Arc::clone(&shared),
            threads: Vec::new(),
            out,
            wall,
            index: index.clone(),
            fast: None,
            reach,
            settings,
            clock,
            size: info.map_or([0, 0], |i| [i.width, i.height]),
            has_sound,
            speed: None,
            exact: Moment::at(extent.span.start()),
            muted: false,
            base: TimeBase::Still(extent.span.start()),
            mode: Mode::Exact,
            shown: None,
            renewed: false,
            fault: None,
            reopening: None,
            joining: None,
            moved: None,
            driven: None,
            settle: None,
            looped: None,
            until: None,
            held: None,
            lost: None,
            _gauges: Shared::gauges(&shared),
        };
        if let (Some(VideoInput { video, thumbs, index: _, fast }), Some(index)) = (video, index) {
            let job = || PictureJob {
                shared: Arc::clone(&shared),
                index: Arc::clone(&index),
                settings,
                fast: None,
                wait: shared.pictures().wait.clone(),
            };
            let picture = job();
            player.spawn("eventfull-player-picture", move || picture_thread(video, &picture))?;
            if let Some(thumbs) = thumbs {
                let (job, size) = (job(), player.size);
                player.spawn("eventfull-player-thumbs", move || thumbs_thread(thumbs, &job, size))?;
            }
            if let Some(fast) = fast {
                player.give_fast(fast)?;
            }
        }
        if let Some(sound) = sound {
            let sh = Arc::clone(&shared);
            player.spawn("eventfull-player-sound", move || sound_thread(sound, &sh, settings))?;
        }
        if let (Some(out), Some(feed)) = (&player.out, feed)
            && let Err(fault) = out.start(feed)
        {
            player.fault = Some(fault);
        }
        player.seek(extent.span.start());
        Ok(player)
    }

    /// Gives the player a fast video in place of the one it had: the earlier one's reader ends, this one's starts, and
    /// fast play shows it from now.
    ///
    /// # Errors
    ///
    /// The player has no video, or its reader's thread could not start: fast play then shows the video's keyframes.
    pub fn give_fast<V: VideoRead + Send + 'static>(&mut self, fast: FastVideo<V>) -> Result<(), PlayerError> {
        let FastVideo { video, index } = fast;
        let Some(video_index) = self.index.clone() else {
            return Err(PlayerError::NoVideo);
        };
        let wait = self.shared.away.as_ref().map(Away::wait);
        let number = {
            let mut p = self.shared.pictures();
            p.fast += 1;
            let earlier = core::mem::replace(&mut p.fast_wait, wait.clone());
            earlier.iter().for_each(ReadWait::end);
            p.fast
        };
        // the earlier reader drops its order and ends
        self.shared.picture_order.notify_all();
        self.fast = None;
        let job = PictureJob {
            shared: Arc::clone(&self.shared),
            index: Arc::clone(&index),
            settings: self.settings,
            fast: Some((video_index, number)),
            wait,
        };
        let spawned = self.spawn("eventfull-player-fast", move || picture_thread(video, &job));
        if spawned.is_ok() {
            self.fast = Some(index);
        }
        if let (Some(speed), Mode::Play { .. }) = (self.speed, self.mode) {
            let t = self.position();
            self.order_play(t, self.mode_of(speed, t));
        }
        spawned
    }

    /// Whether a fast video is given.
    pub fn has_fast(&self) -> bool {
        self.fast.is_some()
    }

    fn spawn(&mut self, name: &str, f: impl FnOnce() + Send + 'static) -> Result<(), PlayerError> {
        let handle = std::thread::Builder::new().name(name.to_owned()).spawn(f).map_err(PlayerError::Spawn)?;
        self.threads.push(handle);
        Ok(())
    }

    /// The ticks the playhead stays within: the extent source's span, else from the video's first frame's start to its
    /// last frame's end, as the index holds now.
    ///
    /// A run being written and a scanned index of a file still being written grow: the extent grows with them. It is
    /// taken from what they hold in memory, so it never waits for a read.
    pub fn extent(&self) -> TickSpan {
        self.reach.extent().span
    }

    /// Whether the extent's end still moves on: play stops there without pausing and goes on as it moves
    /// ([Extent::live]).
    pub fn is_live(&self) -> bool {
        self.reach.extent().live
    }

    /// Whether the player has video; without video it plays sound only, and nothing is on screen.
    pub fn has_video(&self) -> bool {
        self.index.is_some()
    }

    /// The speed while playing; none while paused.
    pub fn speed(&self) -> Option<Speed> {
        self.speed
    }

    /// Whether the sound is muted.
    pub fn is_muted(&self) -> bool {
        self.muted
    }

    /// Whether the sound device is the clock now.
    pub fn on_sound_clock(&self) -> bool {
        matches!(self.base, TimeBase::Sound { .. })
    }

    /// Why the sound device stopped, once it has, or why it could not be opened: the player then runs on the wall clock. None
    /// again once a device was opened in its place ([Player::reopen_with]).
    pub fn sound_fault(&self) -> Option<&AudioFault> {
        self.fault.as_ref()
    }

    /// The last failure of a reader to read; one of the sound's source is over once [Player::renew_sound] made it give sound
    /// again.
    pub fn reader_fault(&self) -> Option<ReaderFault> {
        self.shared.pictures().fault.clone()
    }

    /// The frame index the player reads by; none without video.
    pub fn index(&self) -> Option<&Arc<dyn FrameIndex>> {
        self.index.as_ref()
    }

    /// The frame source for the frame view and the picture lane; none without video.
    pub fn frames(&self) -> Option<PlayerFrames> {
        let index = Arc::clone(self.index.as_ref()?);
        Some(PlayerFrames::new(Arc::clone(&self.shared), index, self.clock, self.size, self.settings))
    }

    /// The frame on screen as of the last [Player::update].
    pub fn on_screen(&self) -> Option<&OnScreen> {
        self.shown.as_ref()
    }

    /// Whether sound plays at `speed` now: forward at any whole speed, never backward, nor below real time, where the time
    /// stretch has no sound to give (TL-397).
    fn sound_plays(&self, speed: Speed) -> bool {
        self.out.is_some() && !self.muted && self.fault.is_none() && speed.whole().is_some_and(|times| times > 0)
    }

    /// Plays at `speed` from the playhead: forward on the sound device's clock, the sound at its own pitch at any speed
    /// (TL-154); backward and below real time without sound on the wall clock (TL-397). Past [PlayerSettings::fast_above] the fast video where it
    /// covers the playhead, else keyframes only.
    pub fn play(&mut self, speed: Speed) {
        let t = self.position();
        self.speed = Some(speed);
        self.settle = None;
        if let Some(lost) = self.lost.filter(|l| l.stands && !speed.is_reverse()) {
            // what is decoded is from before the drop
            self.go_on_past_front(lost.span.start());
            return;
        }
        let mode = self.mode_of(speed, t);
        if self.mode != mode {
            self.order_play(t, mode);
        }
        self.start_clock(t);
    }

    /// How the picture readers decode at `speed` with the playhead at `t`.
    fn mode_of(&self, speed: Speed, t: Tick) -> Mode {
        let times = times_up(speed);
        let pace = if times <= self.settings.fast_above {
            Pace::Every
        } else if self.fast_covers(t) {
            Pace::Fast
        } else {
            Pace::Keyframes { stride: u64::from(times) }
        };
        Mode::Play { reverse: speed.is_reverse(), pace }
    }

    /// Whether the fast video's frames reach over `t`.
    fn fast_covers(&self, t: Tick) -> bool {
        // over another PC from memory alone: the host's thread waits for no read
        let extent = if self.shared.away.is_some() { extent_known } else { extent_of };
        self.fast.as_ref().and_then(|f| extent(&**f)).is_some_and(|e| e.start() <= t && t < e.end())
    }

    fn order_play(&mut self, from: Tick, mode: Mode) {
        self.mode = mode;
        if let Mode::Play { reverse, pace } = mode {
            self.shared.order_pictures(PictureOrder::Play { from, reverse, pace });
            self.renewed = true;
        }
    }

    /// Pauses at the playhead. After fast play the video's frame at the playhead decodes, in place of the fast
    /// video's picture or the keyframe on screen.
    pub fn pause(&mut self) {
        let t = self.position();
        self.halt(t);
    }

    /// Stops at `t`: no speed, the sound quiet, and after fast play the video's frame at `t` ordered.
    fn halt(&mut self, t: Tick) {
        self.speed = None;
        self.held = None;
        self.base = TimeBase::Still(t);
        self.quiet();
        if matches!(self.mode, Mode::Play { pace: Pace::Fast | Pace::Keyframes { .. }, .. }) {
            self.mode = Mode::Exact;
            self.shared.order_pictures(PictureOrder::Exact { at: t });
        }
    }

    /// Moves the playhead to `t`, within the video: the frame on screen at `t` exactly, play going on from there.
    pub fn seek(&mut self, t: Tick) {
        self.lost = None;
        self.jump(t, false);
    }

    /// Plays forward from `behind` before the extent's end, within what is held: a live stream's present, as far behind it as
    /// the host wants to stand.
    pub fn go_live(&mut self, behind: Ticks) {
        self.lost = None;
        self.speed = Some(Speed::FORWARD);
        let end = self.extent().end();
        self.jump(Tick(end.0.saturating_sub(behind.0.max(0))), false);
    }

    /// How far the playhead is before the extent's end now.
    pub fn behind(&mut self) -> Ticks {
        let end = self.extent().end();
        Ticks(end.0.saturating_sub(self.position().0).max(0))
    }

    /// The stretch dropped under the playhead: from where it stood to where it went, until the next seek. None while nothing
    /// was.
    ///
    /// An extent that keeps the last minutes of a stream loses its oldest part ([ExtentSource]). A playhead that stands paused
    /// there goes along with the first tick held, its picture still on screen; play then goes on
    /// [PlayerSettings::front_margin] past it. So does play overtaken by the drop.
    pub fn lost(&self) -> Option<TickSpan> {
        self.lost.map(|l| l.span)
    }

    /// The first tick held is `start`, past the playhead `t`: where the playhead goes ([Self::lost]).
    fn overtaken(&mut self, t: Tick, start: Tick) -> Tick {
        if self.speed.is_some_and(|s| !s.is_reverse()) {
            return self.go_on_past_front(t);
        }
        let from = self.lost.filter(|l| l.stands).map_or(t, |l| l.span.start());
        let span = TickSpan::new(from, start).unwrap_or(TickSpan::instant(start));
        self.lost = Some(Lost { span, stands: true });
        self.base = TimeBase::Still(start);
        if matches!(self.mode, Mode::Play { .. }) {
            // the pictures decoded ahead are of what went: the one on screen stays
            self.mode = Mode::Exact;
            self.shared.order_pictures(PictureOrder::Idle);
        }
        start
    }

    /// Goes on [PlayerSettings::front_margin] past the first tick held, what was before it lost from `from` on.
    fn go_on_past_front(&mut self, from: Tick) -> Tick {
        let held = self.extent();
        let half = held.end().0.saturating_sub(held.start().0) / 2;
        let to = Tick(held.start().0.saturating_add(ticks_in(self.settings.front_margin).min(half)));
        let span = TickSpan::new(from, to).unwrap_or(TickSpan::instant(to));
        self.lost = Some(Lost { span, stands: false });
        self.jump(to, false);
        to
    }

    /// Moves the playhead to `t` while the person drags it. Paused, a preview shows at once: the fast video's picture
    /// where it covers `t`, else the keyframe before it. The exact frame decodes once the playhead stood still for
    /// [PlayerSettings::scrub_settle] by the wall clock, taken by an [Player::update] after that; the latest scrub
    /// wins. While playing it is a seek.
    pub fn scrub(&mut self, t: Tick) {
        self.lost = None;
        self.jump(t, self.speed.is_none());
    }

    fn jump(&mut self, t: Tick, preview: bool) {
        let span = self.reach.extent().span;
        let t = t.clamp(span.start(), last_tick(span));
        let preview = preview && self.index.is_some();
        self.exact = Moment::at(t);
        self.shared.playhead.store(t.0, Ordering::Release);
        let seek = logweaver_marks::async_span!("player.seek", tick: i64 = t.0);
        if self.index.is_some() {
            self.shared.pictures().next_seek = Some(seek);
        } else {
            seek.end();
        }
        if let Some(speed) = self.speed {
            self.order_play(t, self.mode_of(speed, t));
            self.start_clock(t);
        } else {
            self.mode = Mode::Exact;
            self.base = TimeBase::Still(t);
            if preview {
                let fast = self.fast_covers(t);
                self.shared.order_pictures(PictureOrder::Preview { at: t, fast });
                self.settle = Some(Settle { at: t, since: self.wall.now() });
            } else {
                self.settle = None;
                self.shared.order_pictures(PictureOrder::Exact { at: t });
            }
        }
    }

    /// How long until a scrub's exact frame is ordered, by the wall clock: none when none waits. A host repaints
    /// after it, so the [Player::update] that orders it runs.
    pub fn settles_in(&self) -> Option<Duration> {
        let s = self.settle?;
        let left = self.settle() - (self.wall.now() - s.since) - SETTLE_SLACK;
        Some(Duration::try_from_secs_f64(left.get()).unwrap_or(Duration::ZERO))
    }

    fn settle(&self) -> FloatSecs {
        FloatSecs::of(f64::from(self.settings.scrub_settle.get()) / 1000.0)
    }

    /// The video's frame on screen at `t`; over another PC none while its index reads it.
    fn ordinal_at(&self, t: Tick) -> Option<u64> {
        let index = self.index.as_ref()?;
        if self.shared.away.is_none() {
            return index.ordinal_at(t);
        }
        match index.poll_ordinal_at(t) {
            Poll::Ready(o) => o,
            Poll::Pending => None,
        }
    }

    /// Orders the exact frame of the last scrub once the playhead stood still long enough, unless the preview is it.
    fn settle_scrub(&mut self) {
        let Some(s) = self.settle else { return };
        if self.speed.is_some() {
            self.settle = None;
            return;
        }
        if (self.wall.now() - s.since + SETTLE_SLACK).get() < self.settle().get() {
            return;
        }
        self.settle = None;
        let o = self.ordinal_at(s.at);
        let p = self.shared.pictures();
        let exact = o.is_some_and(|o| p.queue.back().is_some_and(|f| !f.stand_in && f.stands_for(o)));
        drop(p);
        if !exact {
            self.shared.order_pictures(PictureOrder::Exact { at: s.at });
        }
    }

    /// Mutes or unmutes the sound; while playing forward the clock moves between the device and the wall.
    pub fn set_muted(&mut self, muted: bool) {
        if self.muted != muted {
            self.muted = muted;
            if let Some(speed) = self.speed {
                let t = self.position();
                self.speed = Some(speed);
                self.start_clock(t);
            }
        }
    }

    /// Opens the sound's source anew while it plays, for a host whose sound changed: a track muted, a track that begins.
    /// It returns at once, waiting for neither the source nor the device.
    ///
    /// The sound heard plays on from what the feed holds, at most [PlayerSettings::sound_ahead]. The new one is read from
    /// the next sample the device takes and takes over in [PlayerSettings::renew_fade] once it is ready; the playhead
    /// neither jumps nor stops, and the pictures are untouched. A new sound later than that is [RenewalState::Late]:
    /// silence, the playhead going on, until it comes in at its place. A new source that fails says so by
    /// [Player::reader_fault]: the old sound plays out and the wall clock goes on, and a later call tries again.
    ///
    /// A call during a renewal lets that one take over first, unless it had [PlayerSettings::sound_ahead] of play and is
    /// still not ready; then the source is opened once more for every call meanwhile. A pause, a seek, a change of speed and
    /// a loop's wrap order the sound anew and end the renewal.
    pub fn renew_sound(&mut self) -> Renewed {
        let t = self.position();
        let Some(speed) = self.speed.filter(|&s| self.sound_plays(s)) else {
            return Renewed::Idle;
        };
        self.shared.sound_retried.store(true, Ordering::Release);
        if let Some(held) = self.held {
            self.hold(speed, t);
            if let Some(again) = &mut self.held {
                again.lacked |= held.lacked;
            }
            return Renewed::Anew;
        }
        if let TimeBase::Sound { generation, .. } = self.base {
            self.shared.renew_sound(generation);
            Renewed::Crossing
        } else {
            self.start_clock(t);
            Renewed::Anew
        }
    }

    /// Where the renewal of the sound under way stands ([Player::renew_sound]); none once the new sound took over or failed,
    /// and while none is asked.
    pub fn renewal(&self) -> Option<RenewalState> {
        let TimeBase::Sound { generation, .. } = self.base else {
            return None;
        };
        self.shared.feed()?.renewal(generation)
    }

    /// Waits until no renewal of the sound is under way or `timeout` passes: whether none is. For tests and offline renders
    /// on a manual clock, as [Player::wait_ready].
    ///
    /// # Panics
    ///
    /// A thread panicked while it held the sound feed.
    pub fn wait_renewed(&self, timeout: Duration) -> bool {
        self.shared.feed().is_none_or(|f| f.wait_renewed(timeout))
    }

    /// How long the sound device takes to play a sample given to it now; zero without sound.
    ///
    /// Play on the sound starts the sound this far ahead of the playhead, within what the extent holds, so the first
    /// sound heard is the playhead's; no further than the extent's end. A host that wants a given sample given to the
    /// device first, such as one keeping live sound a lag behind a run's edge, seeks this far before it.
    pub fn latency(&self) -> Duration {
        self.out.as_ref().map_or(Duration::ZERO, |o| o.latency())
    }

    /// Starts the clock at `t` at the current speed: the sound device's where sound plays, else the wall's.
    ///
    /// The sound starts the device's latency ahead of `t`, no further than the extent's end, and the wall moves the
    /// playhead on from `t` until the sound is heard ([Join]).
    ///
    /// Over files of another PC, and over a live extent with a refill, play stands at `t` until its readers have read ahead
    /// ([Held]).
    fn start_clock(&mut self, t: Tick) {
        let Some(speed) = self.speed else { return };
        if self.shared.away.is_some() || self.refill().is_some() {
            self.hold(speed, t);
            self.hold_or_go();
        } else {
            let sound = self.start_sound(speed, t, Gate::Open);
            self.run_clock(speed, t, sound);
        }
    }

    /// Orders the sound that plays from `t` at `speed`, behind `gate`: its first tick and generation; none, and the sound
    /// quiet, where none plays.
    fn start_sound(&self, speed: Speed, t: Tick, gate: Gate) -> Option<(Tick, u64)> {
        if self.sound_plays(speed) {
            let times = times_up(speed);
            let extent = self.reach.extent();
            // the edge for this speed before the reader starts: a loop's end bounds the sound from its first read
            self.tell_edge(extent);
            let ahead_s = self.latency().as_secs_f64() * f64::from(times);
            let ahead = (ahead_s * TICKS_PER_SECOND as f64).round() as i64;
            let end = self
                .looped
                .map_or(extent.span, |l| TickSpan::new(l.start(), l.end().min(extent.span.end())).unwrap_or(l));
            let from = Tick(t.0.saturating_add(ahead)).min(last_tick(end)).max(t);
            Some((from, self.shared.order_sound(Some(from), times, gate)))
        } else {
            self.quiet();
            None
        }
    }

    /// Runs the clock from `t` at `speed`: on `sound` as [Self::start_sound] ordered it, else on the wall.
    fn run_clock(&mut self, speed: Speed, t: Tick, sound: Option<(Tick, u64)>) {
        let wall = self.wall.now();
        self.base = match sound {
            Some((from, generation)) => TimeBase::Sound {
                from,
                generation,
                heard: 0,
                times: times_up(speed),
                join: Join::Wall { from: t, wall },
            },
            None => TimeBase::Wall { from: self.exact_at(t), wall, speed },
        };
    }

    /// Stands play at `t`, its sound ordered from there and kept from the device, until [Self::hold_or_go] lets it go on:
    /// the picture and the sound then start together.
    fn hold(&mut self, speed: Speed, t: Tick) {
        self.base = TimeBase::Still(t);
        let sound = self.start_sound(speed, t, Gate::Shut);
        self.held = Some(Held { sound, lacked: self.lacks(speed), refills: false });
    }

    /// [PlayerSettings::live_refill] in ticks, over a live extent; none where it is 0.
    fn refill(&self) -> Option<i64> {
        let refill = ticks_in(self.settings.live_refill);
        (refill > 0 && self.is_live()).then_some(refill)
    }

    /// Where forward play at `t` ran dry: the last tick of a live extent once all up to it is played, or given to the
    /// device. It is the end the sound reader stopped at, not the extent's now: that may have moved on since.
    fn dry_at(&self, speed: Speed, t: Tick) -> Option<Tick> {
        if speed.is_reverse() || self.refill().is_none() {
            return None;
        }
        if let (TimeBase::Sound { generation, .. }, Some(feed), false) = (self.base, self.shared.feed(), self.stop_edge()) {
            // under the order's lock the edge does not move, and the feed's mark is of it
            let s = self.shared.sound();
            let p = feed.position();
            let given = p.generation == generation && p.at_edge && p.taken >= p.added;
            if let (true, Some(edge)) = (given, s.edge) {
                return Some(Tick(edge.0.saturating_sub(1)).max(t));
            }
        }
        (t >= last_tick(self.extent())).then_some(t)
    }

    /// Whether play at `speed` that ran dry at `t` still waits for more to be ahead of it.
    fn refills(&self, speed: Speed, t: Tick) -> bool {
        let ahead = self.extent().end().0.saturating_sub(t.0);
        self.refill().is_some_and(|r| ahead < r.saturating_mul(i64::from(times_up(speed))))
    }

    /// Stands play where a reader ran short of bytes of another PC, or where it ran dry at a live extent's end, and lets it go
    /// on once every reader has read half of what it keeps ahead.
    fn hold_or_go(&mut self) {
        let Some(speed) = self.speed else { return };
        let Some(mut held) = self.held else {
            if self.refill().is_some() {
                let t = self.position();
                if self.speed == Some(speed)
                    && self.held.is_none()
                    && let Some(end) = self.dry_at(speed, t)
                {
                    self.hold(speed, end);
                    if let Some(held) = &mut self.held {
                        held.refills = true;
                    }
                    return;
                }
            }
            if self.shared.away.is_none() {
                return;
            }
            if self.is_short(speed) {
                let t = self.position();
                // the clock may have reached an end or a loop's, which orders anew
                if self.speed == Some(speed) && self.held.is_none() {
                    self.hold(speed, t);
                }
            }
            return;
        };
        if let (true, TimeBase::Still(t)) = (held.refills, self.base) {
            if self.refills(speed, t) {
                return;
            }
            // the sound anew: it starts the device's latency ahead of the playhead, which the extent now reaches past
            self.hold(speed, t);
            let Some(anew) = self.held else { return };
            held = anew;
        }
        held.lacked |= self.lacks(speed);
        self.held = Some(held);
        let (true, TimeBase::Still(t)) = (self.is_filled(held), self.base) else {
            return;
        };
        self.held = None;
        if let (Some((_, generation)), Some(feed)) = (held.sound, self.shared.feed()) {
            feed.open_gate(generation);
        }
        self.run_clock(speed, t, held.sound);
    }

    /// Whether a reader that plays at `speed` lacks bytes of another PC now.
    fn lacks(&self, speed: Speed) -> bool {
        let picture = self.index.is_some() && self.shared.pictures().lacks();
        picture || (self.sound_plays(speed) && self.shared.sound().lacks())
    }

    /// Whether play at `speed` has run out of pictures or of sound because bytes are away.
    fn is_short(&self, speed: Speed) -> bool {
        if self.index.is_some() {
            let p = self.shared.pictures();
            if p.queue.is_empty() && p.lacks() {
                return true;
            }
        }
        let (TimeBase::Sound { generation, .. }, Some(feed)) = (self.base, self.shared.feed()) else {
            return false;
        };
        let p = feed.position();
        let is_dry = p.generation == generation && !p.ended && !p.at_edge && p.taken >= p.added;
        is_dry && self.sound_plays(speed) && self.shared.sound().lacks()
    }

    /// Whether the readers hold half of what they keep ahead, or all there is.
    fn is_filled(&self, held: Held) -> bool {
        let half = (self.settings.pictures_ahead / 2).max(1);
        let picture = self.index.is_none() || {
            let p = self.shared.pictures();
            p.done || p.queue.len() >= half
        };
        let sound = match (held.sound, self.shared.feed()) {
            (Some((_, generation)), Some(feed)) => feed.is_half_full(generation),
            _ => true,
        };
        picture && sound
    }

    /// What the player waits for, over files of another PC ([Self::over], TL-379): [Missed::NotHere] while bytes are on their
    /// way, [Missed::Link] while the other PC is not reached; none while it has what it needs, and for files of this PC.
    ///
    /// Playing, it says so where the playhead stands for bytes: play goes on through what is here, also without the link.
    /// Paused, where the frame at the playhead is not on screen yet. It goes on by itself when the bytes come.
    ///
    /// Over a live extent with [PlayerSettings::live_refill] it says [Missed::NotHere] while play that ran dry waits for more.
    pub fn waiting(&self) -> Option<Missed> {
        if self.held.is_some_and(|h| h.refills) {
            return Some(Missed::NotHere);
        }
        let away = self.shared.away.as_ref()?;
        let waits = match (self.held, self.speed) {
            (Some(held), _) => held.lacked,
            (None, Some(_)) => false,
            (None, None) => {
                let t = self.shared.playhead();
                let shown = self.ordinal_at(t).zip(self.on_screen());
                let is_shown = shown.is_some_and(|(o, f)| !f.stand_in && f.stands_for(o));
                let p = self.shared.pictures();
                self.index.is_some() && p.lacks() && !is_shown && !self.ready(&p, t)
            }
        };
        waits.then(|| away.why())
    }

    /// Stops the sound reader and drops the waiting sound.
    fn quiet(&self) {
        if self.has_sound {
            self.shared.order_sound(None, 1, Gate::Open);
        }
    }

    /// The playhead now, by the clock, within the extent. Play pauses at either end, except at the end of a live
    /// extent: there the playhead stands until the end moves on, still playing.
    ///
    /// Below real time it stands between two ticks: the one it is about to pass is its tick, [Self::place] the exact place.
    pub fn position(&mut self) -> Tick {
        let t = self.look();
        self.exact = self.exact_at(t);
        t
    }

    /// The exact place of [Self::position] (TL-397): between two ticks below real time, where play goes on by less than a tick
    /// a frame.
    pub fn place(&mut self) -> Moment {
        self.position();
        self.exact
    }

    /// The exact place where it lies at `t` or beside it, else `t` itself: the playhead went elsewhere.
    fn exact_at(&self, t: Tick) -> Moment {
        let m = self.exact;
        if m.floor() == t || m.ceil() == Some(t) { m } else { Moment::at(t) }
    }

    /// Stops play at `t`, the end it reached.
    fn end_at(&mut self, t: Tick) -> Tick {
        self.exact = Moment::at(t);
        self.halt(t);
        t
    }

    /// Where the wall clock has the playhead, at the speed `speed` from `from` at its time `wall`.
    fn walled(&mut self, from: Moment, wall: FloatSecs, speed: Speed) -> Tick {
        let now = self.wall.now();
        let slow = speed.whole().is_none().then(|| speed.reach(from, now - wall, TICK_RATE)).flatten();
        self.exact = slow.unwrap_or_else(|| Moment::at(wall_tick(from.floor(), wall, now, speed.lossy())));
        // playing backward, the tick below is still ahead
        let tick = if speed.is_reverse() { self.exact.ceil() } else { None };
        tick.unwrap_or(self.exact.floor())
    }

    /// Reads the clock: [Self::position], its exact place set where the wall clock tells one.
    fn look(&mut self) -> Tick {
        let extent = self.reach.extent();
        self.tell_edge(extent);
        let t = match self.base {
            TimeBase::Still(t) => t,
            TimeBase::Sound { from, generation, heard, times, join } => {
                let last = last_tick(extent.span);
                self.sound_position(SoundBase { from, generation, held: heard, times, join }, last)
            }
            TimeBase::Wall { from, wall, speed } => self.walled(from, wall, speed),
        };
        let (start, last) = (extent.span.start(), last_tick(extent.span));
        if t < start && !self.speed.is_some_and(|s| s.is_reverse()) {
            return self.overtaken(t, start);
        }
        if let Some(back) = self.loop_back(t, extent.span) {
            self.jump(back, false);
            return back;
        }
        let reverse = self.speed.is_some_and(|s| s.is_reverse());
        let stop = self.until.filter(|&stop| self.speed.is_some() && if reverse { t <= stop } else { t >= stop });
        if let Some(stop) = stop {
            return self.end_at(stop.clamp(start, last));
        }
        if self.speed.is_some() && ((!reverse && t >= last && !extent.live) || (reverse && t <= start)) {
            return self.end_at(t.clamp(start, last));
        }
        t.clamp(start, last)
    }

    /// Where the sound reader stops: a live extent's end, and playing forward the loop's end or where play pauses, so
    /// no sound past it is heard.
    fn edge(&self, extent: Extent) -> Option<Tick> {
        let live = extent.live.then_some(extent.span.end());
        match (live, self.stop_ahead()) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Tells the sound reader where it stops, and the feed whether a wait there is one to smooth: at the end of a live
    /// `extent`, not where play wraps or pauses.
    fn tell_edge(&self, extent: Extent) {
        self.shared.set_edge(self.edge(extent), extent.live);
        if let Some(feed) = self.shared.feed() {
            // over another PC the sound also dies away into a wait for its bytes
            feed.set_smooths((extent.live || self.shared.away.is_some()) && !self.stop_edge());
        }
    }

    /// Where forward play wraps or pauses, short of the extent's end: the loop's end, else [Self::set_until]'s.
    fn stop_ahead(&self) -> Option<Tick> {
        let ends = self.looped.map(TickSpan::end).or(self.until);
        ends.filter(|_| self.speed.is_some_and(|s| !s.is_reverse()))
    }

    /// Whether the sound reader's edge is where play wraps or pauses rather than a live extent's end: one the clock
    /// plays up to.
    fn stop_edge(&self) -> bool {
        let extent = self.reach.extent();
        self.stop_ahead()
            .is_some_and(|stop| self.edge(extent) == Some(stop) && !(extent.live && extent.span.end() <= stop))
    }

    /// Where play at the playhead `t` goes back to while it loops: the loop's start once forward play reaches its
    /// end (or the last tick of `extent`, the last a play reaches) or lies outside it, the loop's end once backward
    /// play reaches its start or lies outside it. None while it plays on, and for a loop dropped whole.
    fn loop_back(&self, t: Tick, extent: TickSpan) -> Option<Tick> {
        let last = last_tick(extent);
        let looped = self.looped.filter(|l| l.end() > extent.start() || extent.start() == extent.end());
        let (l, speed) = (looped?, self.speed?);
        if speed.is_reverse() {
            (t <= l.start() || t > l.end()).then_some(l.end())
        } else {
            (t < l.start() || t >= l.end().min(last)).then_some(l.start())
        }
    }

    /// Loops play over `span` (TL-212): forward from its start to its end and back to its start, backward the other
    /// way, until a loop of none; the sound stops at its end. A playhead outside it goes to its start (its end
    /// backward) at the next read of the clock. An empty span loops nothing. [Player::drive] sets it from the view.
    pub fn set_loop(&mut self, span: Option<TickSpan>) {
        let span = span.filter(|s| s.start() < s.end());
        if self.looped != span {
            self.looped = span;
            let extent = self.reach.extent();
            self.tell_edge(extent);
        }
    }

    /// Pauses play at `until`, reached forward or backward, with no sound past it (TL-359); none: play runs on to the
    /// extent's ends. A loop goes before it. [Player::drive] sets it from the view.
    pub fn set_until(&mut self, until: Option<Tick>) {
        if self.until != until {
            self.until = until;
            let extent = self.reach.extent();
            self.tell_edge(extent);
        }
    }

    /// The span play loops over; none: no loop.
    pub fn looped(&self) -> Option<TickSpan> {
        self.looped
    }

    /// The tick heard by now, each sample heard `times` of the source, carried over from the wall by `join` within the
    /// extent's `last` tick; a failed device or the sound's end hands the clock to the wall.
    ///
    /// The sound heard is the furthest sample of this generation the device has said it heard, `held` until now: it
    /// never goes back by design. A device whose clock steps back holds the playhead until its clock passes it
    /// again, a stalled one holds it until it plays on or reports a fault, one that jumps ahead moves it ahead.
    fn sound_position(&mut self, base: SoundBase, last: Tick) -> Tick {
        let SoundBase { from, generation, times, .. } = base;
        let (Some(out), Some(feed)) = (&self.out, self.shared.feed()) else {
            return from;
        };
        let now = self.wall.now();
        let (t, SoundBase { held: heard, join, .. }) = base.stand(feed.shape(), out.heard(), last, now);
        self.base = TimeBase::Sound { from, generation, heard, times, join };
        let p = feed.position();
        let fault = out.fault();
        // all the sound taken: the wall plays the device's latency out, so the clock runs on without a stall; so too
        // at a loop's end (TL-212) and where play pauses (TL-359), where the reader waits for what only the clock's reaching it does
        let stops = p.ended || (p.at_edge && self.stop_edge());
        let over = p.generation == generation && stops && p.taken >= p.added;
        if fault.is_some() || over {
            let speed = self.speed.unwrap_or(Speed::FORWARD);
            match fault {
                Some(f) => self.lose_device(f),
                None => self.quiet(),
            }
            self.base = TimeBase::Wall { from: Moment::at(t), wall: now, speed };
        }
        t
    }

    /// Reads the clock and takes the frame on screen at it from the queue: the frame shown now. Fast play moves
    /// between the fast video and the video's keyframes where the playhead crosses an end of the fast video.
    ///
    /// Over files of another PC it also stands play where bytes are missing and lets it go on ([Self::waiting]). It opens a
    /// lost sound device again ([Self::reopen_with]).
    pub fn update(&mut self) -> Option<&OnScreen> {
        self.watch_device();
        self.hold_or_go();
        self.join_sound();
        let t = self.position();
        self.shared.playhead.store(t.0, Ordering::Release);
        self.settle_scrub();
        if let (Some(speed), Mode::Play { pace: Pace::Fast | Pace::Keyframes { .. }, .. }) = (self.speed, self.mode) {
            let mode = self.mode_of(speed, t);
            if mode != self.mode {
                self.order_play(t, mode);
            }
        }
        // without video nothing is on screen
        let Some(index) = &self.index else { return None };
        // the index of the reader that serves the order: the fast video's for fast play
        let fast = self.fast.as_ref().filter(|_| matches!(self.mode, Mode::Play { pace: Pace::Fast, .. }));
        let len = fast.unwrap_or(index).len();
        let mut p = self.shared.pictures();
        p.index_len = len;
        let mut took = false;
        match self.mode {
            Mode::Exact => {
                if let Some(last) = p.queue.back() {
                    self.shown = Some(last.clone());
                }
            }
            Mode::Play { reverse: false, .. } => {
                while p.queue.front().is_some_and(|f| f.start <= t) {
                    self.shown = p.queue.pop_front();
                    self.renewed = false;
                    took = true;
                }
            }
            Mode::Play { reverse: true, .. } => {
                if self.renewed || self.shown.as_ref().is_none_or(|s| s.start > t) {
                    while p.queue.front().is_some_and(|f| f.start > t) {
                        p.queue.pop_front();
                        took = true;
                    }
                    if let Some(f) = p.queue.pop_front() {
                        self.shown = Some(f);
                        self.renewed = false;
                        took = true;
                    }
                }
            }
        }
        p.on_screen.clone_from(&self.shown);
        let grown = p.awaits_index.is_some_and(|awaited| len > awaited);
        if grown {
            // the reader goes on once its thread runs: until then its order is not done, or [Self::wait_ready] says so too early
            p.done = false;
        }
        drop(p);
        if took || grown {
            self.shared.picture_order.notify_all();
        }
        self.shown.as_ref()
    }

    /// Whether the frame on screen is the one at the playhead `t`: the reader has decoded past it, or has finished and
    /// no scrub's exact frame waits to be ordered. Without video there is no frame to wait for.
    fn ready(&self, p: &Pictures, t: Tick) -> bool {
        self.index.is_none()
            || self.settle.is_none() && p.done
            || match self.mode {
                Mode::Exact => false,
                Mode::Play { reverse: false, .. } => p.queue.back().is_some_and(|f| f.start > t),
                Mode::Play { reverse: true, .. } => !self.renewed && self.shown.as_ref().is_some_and(|s| s.start <= t),
            }
    }

    /// Updates until the frame on screen is the one at the playhead or `timeout` passes: whether it is. For tests and
    /// offline renders on a manual clock, where the readers must keep up whatever the machine's load. After a scrub
    /// that waits for the wall clock to pass [PlayerSettings::scrub_settle]: a manual clock is moved on first.
    ///
    /// # Panics
    ///
    /// A reader thread panicked while it held the picture queue.
    pub fn wait_ready(&mut self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            self.update();
            let t = self.shared.playhead();
            let p = self.shared.pictures();
            if p.stopped || self.ready(&p, t) {
                drop(p);
                // frames pushed since the update above are taken now
                self.update();
                return true;
            }
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                return false;
            };
            if matches!(self.mode, Mode::Play { .. }) && !p.queue.is_empty() {
                // frames pushed since the update above, all of them due: a full queue is taken first, or the reader waits
                // for its room while this waits for the reader
                continue;
            }
            // a scrub's exact frame is ordered by an update once the wall clock passed its settle
            let left = self.settles_in().map_or(left, |s| s.min(left).max(SETTLE_POLL));
            // checked and waited under one guard: a frame pushed after the check wakes the wait
            let waited = self.shared.pushed.wait_timeout(p, left).expect("the picture queue's lock is not poisoned");
            drop(waited);
        }
    }

    /// The clock the playhead goes by over `extent` until the next look: the sound heard, else the wall.
    fn play_clock(&self, extent: TickSpan) -> Arc<dyn PlayClock> {
        if self.held.is_some() {
            return Arc::new(StillClock);
        }
        match (self.base, &self.out, self.shared.feed()) {
            (TimeBase::Sound { from, generation, heard, times, join }, Some(out), Some(feed)) => Arc::new(SoundClock {
                base: SoundBase { from, generation, held: heard, times, join },
                out: Arc::downgrade(out),
                shape: feed.shape(),
                last: last_tick(extent),
                wall: Arc::clone(&self.wall),
            }),
            _ => Arc::clone(&self.wall),
        }
    }

    /// Drives `view` as its host player ([PlaySource::Host]), once a frame: follows its transport (play, pause, the
    /// J / K / L speeds), seeks where the person put its cursor, loops the selection while the view loops it
    /// ([ViewState::loop_span], TL-212), pauses at the end of the recorded stretch it plays to ([ViewState::play_until],
    /// TL-359), and puts the playhead at the clock. A stop at an end pauses the transport. Views linked to it go on by
    /// the player's own clock, the sound heard or the wall, between two calls ([ViewState::drive_by]).
    ///
    /// A linked view takes in its context first ([ViewState::sync]): a cursor put in another view is a seek, not
    /// overwritten by the playhead.
    ///
    /// # Errors
    ///
    /// The view could not follow the playhead: its window lies past the clock's ticks.
    pub fn drive(&mut self, view: &mut ViewState) -> Result<(), WindowError> {
        // the time stretch makes sound shorter, never longer
        let slow = if self.has_sound { SlowPlay::Silent } else { SlowPlay::Plays };
        view.transport_mut().set_slow_play(slow);
        if view.transport().source() != PlaySource::Host {
            view.transport_mut().set_source(PlaySource::Host);
        }
        view.sync();
        if let Some(c) = view.cursor()
            && self.driven != Some(c)
        {
            self.scrub(c);
            if let Some(m) = view.cursor_moment().filter(|m| m.floor() == self.exact.floor()) {
                self.exact = m;
                if let TimeBase::Wall { from, .. } = &mut self.base {
                    *from = m;
                }
            }
        }
        self.set_loop(view.loop_span());
        self.set_until(view.play_until());
        let want = view.transport().playing();
        if want != self.speed {
            match want {
                Some(s) => self.play(s),
                None => self.pause(),
            }
        }
        self.update();
        let at = self.exact;
        if self.speed.is_none() && view.transport().playing().is_some() {
            view.transport_mut().pause();
        }
        view.transport_mut().set_waiting(self.waiting());
        let extent = self.reach.extent().span;
        let end = TickSpan::new(extent.start(), last_tick(extent));
        view.drive_by_moment(&self.play_clock(extent), at, end)?;
        self.driven = Some(at.floor());
        Ok(())
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.shared.stop();
        if let Some(out) = &self.out {
            out.stop();
        }
        for t in self.threads.drain(..) {
            // a reader that panicked has nothing left to stop; its panic was printed by the runtime
            let _panicked = t.join();
        }
    }
}

/// The clock of play that stands: the views linked to the player's stand with it.
#[derive(Debug)]
struct StillClock;

impl PlayClock for StillClock {
    fn now(&self) -> FloatSecs {
        FloatSecs::of(0.0)
    }
}

/// Wakes the readers of `shared` when bytes of another PC came, for as long as the player is here.
fn tell_arrivals(shared: &Arc<Shared>) {
    let Some(away) = &shared.away else { return };
    let player = Arc::downgrade(shared);
    away.files().on_arrival(Arc::new(move || {
        let player = player.upgrade();
        if let Some(shared) = &player {
            shared.arrived();
        }
        player.is_some()
    }));
}

impl Reach {
    fn extent(&self) -> Extent {
        match self {
            Self::Host(source) => source.extent(),
            Self::Index { index, opened } => Extent { span: extent_held(&**index, *opened), live: false },
        }
    }
}

/// What the sound clock keeps between two reads: the tick its sound starts at, the feed's generation, the samples
/// heard so far, the speed and how far the playhead has joined the sound.
#[derive(Debug, Clone, Copy)]
struct SoundBase {
    from: Tick,
    generation: u64,
    held: u64,
    times: u8,
    join: Join,
}

impl SoundBase {
    /// The tick heard at the wall's time `now`, when the device of `shape` says it heard `h`, within the extent's `last`
    /// tick, and the base after it.
    fn stand(self, shape: SoundShape, h: Heard, last: Tick, now: FloatSecs) -> (Tick, Self) {
        // a device still playing an older generation's sound has heard none of this one
        let held = if h.generation == self.generation {
            h.samples.max(self.held)
        } else {
            self.held
        };
        let sound = tick_of(shape, self.from, held.saturating_mul(u64::from(self.times)));
        let (t, join) = joined(self.join, Hearing { heard: held > 0, sound, last }, now, self.times);
        (t, Self { held, join, ..self })
    }
}

/// The time played by the sound heard, as the player's playhead goes by it, for the views linked to the player's.
///
/// It goes on from the player's last look at the device. Once the player let the device go, it stands there.
struct SoundClock {
    base: SoundBase,
    out: Weak<dyn AudioOut>,
    shape: SoundShape,
    last: Tick,
    wall: Arc<dyn PlayClock>,
}

impl core::fmt::Debug for SoundClock {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("SoundClock")
            .field("base", &self.base)
            .field("last", &self.last)
            .field("wall", &self.wall)
            .finish_non_exhaustive()
    }
}

impl PlayClock for SoundClock {
    fn now(&self) -> FloatSecs {
        let SoundBase { from, generation, held, times, .. } = self.base;
        let heard = self.out.upgrade().map_or(Heard { generation, samples: held }, |out| out.heard());
        let (t, _) = self.base.stand(self.shape, heard, self.last, self.wall.now());
        let played = t.0.saturating_sub(from.0) as f64 / TICKS_PER_SECOND as f64;
        FloatSecs::of(played / f64::from(times.max(1)))
    }
}

/// Share of the time played by which the playhead runs faster or slower while it closes the gap to the sound heard:
/// a gap of a 10 ms period closes in 100 ms.
const JOIN_SLEW: f64 = 0.1;

/// What the device has played of the sound ordered: whether any of it is heard yet, the tick heard, and the extent's
/// last tick, which the wall does not move the playhead past.
#[derive(Debug, Clone, Copy)]
struct Hearing {
    heard: bool,
    sound: Tick,
    last: Tick,
}

/// The playhead at the wall's time `now` and the join after it, `join` before, at `times` real time.
///
/// The wall stands at the extent's last tick, as the sound does at a live edge, and moves on from there once the edge
/// moves.
fn joined(join: Join, hearing: Hearing, now: FloatSecs, times: u8) -> (Tick, Join) {
    let Hearing { heard, sound, last } = hearing;
    match join {
        Join::Wall { from, wall } => {
            let wall = wall_tick(from, wall, now, f64::from(times));
            let (wall, join) = if wall >= last {
                let held = last.max(from);
                (held, Join::Wall { from: held, wall: now })
            } else {
                (wall, join)
            };
            if heard {
                (wall, Join::Closing { at: wall, ticks: sound.0.saturating_sub(wall.0), wall: now })
            } else {
                (wall, join)
            }
        }
        Join::Closing { at, ticks, wall } => {
            let closed_secs = (now - wall).get().max(0.0) * f64::from(times) * JOIN_SLEW;
            let closed = (closed_secs * TICKS_PER_SECOND as f64).round() as i64;
            let ticks = if ticks > 0 {
                (ticks - closed).max(0)
            } else {
                (ticks + closed).min(0)
            };
            // a stalled device holds the playhead behind the sound; it never goes back
            let t = Tick(sound.0.saturating_sub(ticks)).max(at);
            let ticks = sound.0.saturating_sub(t.0);
            let join = if ticks == 0 {
                Join::Joined
            } else {
                Join::Closing { at: t, ticks, wall: now }
            };
            (t, join)
        }
        Join::Joined => (sound, Join::Joined),
    }
}

/// The tick `times` real time on from `from` by the wall's time `now`, `wall` the wall's time at `from`.
fn wall_tick(from: Tick, wall: FloatSecs, now: FloatSecs, times: f64) -> Tick {
    let ds = (now - wall).get().max(0.0) * times;
    Tick(from.0.saturating_add((ds * TICKS_PER_SECOND as f64).round() as i64))
}

/// How many times real time `speed` is either way, a part of one counted as a whole.
fn times_up(speed: Speed) -> u8 {
    let (num, den) = speed.ratio().parts();
    u8::try_from(num.div_ceil(den)).unwrap_or(u8::MAX)
}

/// The ticks of the player's clock a second.
const TICK_RATE: Ratio64 = Ratio64::int(TICKS_PER_SECOND.unsigned_abs()).expect("not 0");

/// The last tick inside `span`.
fn last_tick(span: TickSpan) -> Tick {
    Tick(span.end().0.saturating_sub(1)).max(span.start())
}

/// The time a scrub's settle may fall short by and still be over: the wall clock's seconds are floats, which round,
/// and a tick is a nanosecond.
const SETTLE_SLACK: FloatSecs = FloatSecs::of(1e-9);

/// The least a wait for a scrub's settle sleeps between two looks at the wall clock.
const SETTLE_POLL: Duration = Duration::from_millis(1);

fn check(s: &PlayerSettings) -> Result<(), PlayerError> {
    let zero = [
        (s.pictures_ahead == 0, "pictures_ahead"),
        (s.sound_ahead.get() == 0, "sound_ahead"),
        (s.sound_chunk_samples == 0, "sound_chunk_samples"),
        (s.reverse_group_frames_min == 0, "reverse_group_frames_min"),
        (s.reverse_group_frames_max == 0, "reverse_group_frames_max"),
        (s.thumbs_kept_max == 0, "thumbs_kept_max"),
        (s.thumb_requests_max == 0, "thumb_requests_max"),
    ];
    match zero.iter().find(|(z, _)| *z) {
        Some((_, name)) => Err(PlayerError::Setting(name)),
        None => Ok(()),
    }
}

/// `time` in ticks.
fn ticks_in(time: Millis<u32>) -> i64 {
    i64::from(time.get()) * (TICKS_PER_SECOND / 1000)
}

/// Samples of `time` at `shape`'s rate, rounded down.
fn samples_in(shape: SoundShape, time: Millis<u32>) -> usize {
    let n = u64::from(shape.rate.get()) * u64::from(time.get()) / 1000;
    usize::try_from(n).unwrap_or(usize::MAX)
}

/// The tick of sample `k` from `from`, the clock's last tick past its range.
fn tick_of(shape: SoundShape, from: Tick, k: u64) -> Tick {
    i64::try_from(k).ok().and_then(|k| shape.tick_of(from, k)).unwrap_or(Tick(i64::MAX))
}
