//! The replay transport (IX-15, IX-21): play, pause, the J / K / L speed ladder, follow, and where the playhead's time
//! comes from.
//!
//! The playhead is the view's cursor. With [PlaySource::Own] the view moves it by a [PlayClock]'s seconds times the
//! speed ([ViewState::advance](crate::ViewState::advance)); with [PlaySource::Host] the host's player owns time (the
//! app's audio position) and puts the playhead each frame ([ViewState::drive](crate::ViewState::drive)), reading the
//! transport to know whether to play and how fast. Either way, follow keeps the playhead in view while playing; a
//! host's own follow time, such as the newest tick of live data, it keeps in view playing or not
//! ([ViewState::follow_to](crate::ViewState::follow_to)).

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

/// The fastest rung of the J / K / L ladder, in times real time.
pub const SPEED_MAX: i8 = 8;

/// Where a page turn of [Follow::Page] puts the playhead: this fraction of the window in from the edge it enters by.
pub const FOLLOW_PAGE_LEAD: f64 = 0.05;

/// Where [Follow::Place] holds the followed time until the host or the person moves it: the window's middle.
pub const FOLLOW_PLACE_DEFAULT: f64 = 0.5;

/// A play speed: a rung of the ladder 1, 2, 4, [SPEED_MAX] times real time, forward or in reverse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Speed(i8);

impl Speed {
    /// Forward in real time.
    pub const FORWARD: Self = Self(1);
    /// Backward in real time.
    pub const REVERSE: Self = Self(-1);

    /// The speed `times` real time: a power of two up to [SPEED_MAX], negative in reverse; none for any other value.
    pub fn new(times: i8) -> Option<Self> {
        let m = times.unsigned_abs();
        (m.is_power_of_two() && m.cast_signed() <= SPEED_MAX).then_some(Self(times))
    }

    /// Times real time, negative in reverse.
    pub fn times(self) -> i8 {
        self.0
    }

    /// Whether it plays backward.
    pub fn is_reverse(self) -> bool {
        self.0 < 0
    }

    /// The next rung the same way, the fastest staying.
    fn faster(self) -> Self {
        if self.0.abs() >= SPEED_MAX { self } else { Self(self.0 * 2) }
    }
}

/// Where the playhead's time comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlaySource {
    /// The view moves the playhead by a [PlayClock]'s seconds times the speed: replay of a capture.
    #[default]
    Own,
    /// The host's player owns time and puts the playhead each frame; the transport says what it was asked to do.
    Host,
}

/// How follow keeps the playhead in view while playing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Follow {
    /// The window turns a page when the playhead leaves it, the playhead [FOLLOW_PAGE_LEAD] in from the edge it
    /// enters by.
    Page,
    /// The playhead stays at the transport's place ([Transport::follow_place]) and the data scrolls under it (TL-140).
    #[default]
    Place,
}

/// Seconds that only go forward, as the transport's own clock reads them.
pub trait PlayClock: Send + Sync {
    /// Seconds since some fixed instant; never less than an earlier reading.
    fn now_s(&self) -> f64;
}

/// The system's monotonic clock, from when it was made.
#[derive(Debug, Clone, Copy)]
pub struct SystemPlayClock {
    since: Instant,
}

impl SystemPlayClock {
    /// A clock at 0 now.
    pub fn new() -> Self {
        Self { since: Instant::now() }
    }
}

impl Default for SystemPlayClock {
    fn default() -> Self {
        Self::new()
    }
}

impl PlayClock for SystemPlayClock {
    fn now_s(&self) -> f64 {
        self.since.elapsed().as_secs_f64()
    }
}

/// A clock the host moves by hand: deterministic replay, offline renders and tests. Clones share the time.
#[derive(Debug, Clone, Default)]
pub struct ManualPlayClock {
    /// The seconds' f64 bits.
    bits: Arc<AtomicU64>,
}

impl ManualPlayClock {
    /// A clock at 0.
    pub fn new() -> Self {
        Self::default()
    }

    /// Moves the clock on by `ds` seconds; a step that is not finite or not above zero changes nothing.
    pub fn step(&self, ds: f64) {
        if ds.is_finite() && ds > 0.0 {
            let add = |bits: u64| Some((f64::from_bits(bits) + ds).to_bits());
            // `add` always answers, so the update cannot fail
            let _was = self.bits.try_update(Ordering::AcqRel, Ordering::Acquire, add);
        }
    }
}

impl PlayClock for ManualPlayClock {
    fn now_s(&self) -> f64 {
        f64::from_bits(self.bits.load(Ordering::Acquire))
    }
}

impl Default for Transport {
    fn default() -> Self {
        Self::new()
    }
}

/// Who last moved the cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorBy {
    /// The person, by a click or a key.
    Pointer,
    /// The playhead playing, on the view's own clock or driven by the host.
    Playhead,
    /// Another view or the host through the shared context.
    Linked,
}

/// A view's play state: playing or paused, the speed, the source of time and follow.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transport {
    source: PlaySource,
    playing: Option<Speed>,
    follow: Follow,
    /// Where [Follow::Place] holds the followed time: a fraction of the window from its start edge, 0 to 1.
    place: f64,
    follow_on: bool,
    detached: bool,
    /// Whether a host's follow time ([ViewState::follow_to](crate::ViewState::follow_to)) moved the window since
    /// follow last took it.
    pub(crate) hosted: bool,
    /// On the own clock: the playhead and the clock's seconds when play last started or changed; none until the next
    /// advance takes them.
    pub(crate) origin: Option<(eventfull_time::Tick, f64)>,
    /// While playing: where the playhead stood when play began or the person last put the cursor; none until the next
    /// playhead move takes it, and while paused.
    pub(crate) from: Option<eventfull_time::Tick>,
}

impl Transport {
    /// Paused, on the view's own clock, following at the window's middle.
    pub fn new() -> Self {
        Self {
            source: PlaySource::Own,
            playing: None,
            follow: Follow::Place,
            place: FOLLOW_PLACE_DEFAULT,
            follow_on: true,
            detached: false,
            hosted: false,
            origin: None,
            from: None,
        }
    }

    /// Where the playhead's time comes from.
    pub fn source(&self) -> PlaySource {
        self.source
    }

    /// Sets where the playhead's time comes from; playing goes on from where the playhead is.
    pub fn set_source(&mut self, source: PlaySource) {
        self.source = source;
        self.origin = None;
    }

    /// The speed while playing; none while paused.
    pub fn playing(&self) -> Option<Speed> {
        self.playing
    }

    /// Plays at `speed` from where the playhead is; follow takes the view again.
    pub fn play(&mut self, speed: Speed) {
        self.playing = Some(speed);
        self.origin = None;
        self.detached = false;
    }

    /// Pauses (K).
    pub fn pause(&mut self) {
        self.playing = None;
        self.origin = None;
        self.from = None;
    }

    /// Pauses while playing, else plays forward in real time (Space).
    pub fn play_pause(&mut self) {
        match self.playing {
            Some(_) => self.pause(),
            None => self.play(Speed::FORWARD),
        }
    }

    /// One rung faster forward while playing forward, else forward in real time (L).
    pub fn forward(&mut self) {
        let next = match self.playing {
            Some(s) if !s.is_reverse() => s.faster(),
            _ => Speed::FORWARD,
        };
        self.play(next);
    }

    /// One rung faster backward while playing backward, else backward in real time (J).
    pub fn reverse(&mut self) {
        let next = match self.playing {
            Some(s) if s.is_reverse() => s.faster(),
            _ => Speed::REVERSE,
        };
        self.play(next);
    }

    /// How follow keeps the playhead in view.
    pub fn follow(&self) -> Follow {
        self.follow
    }

    /// Sets how follow keeps the playhead in view.
    pub fn set_follow(&mut self, follow: Follow) {
        self.follow = follow;
    }

    /// Where [Follow::Place] holds the followed time: a fraction of the window from its start edge, 0 to 1.
    pub fn follow_place(&self) -> f64 {
        self.place
    }

    /// Sets where [Follow::Place] holds the followed time, a fraction of the window from its start edge: a place past
    /// either edge stops at it, as the handle that sets it does.
    ///
    /// # Errors
    ///
    /// A place that is not finite; the place stays.
    pub fn set_follow_place(&mut self, place: f64) -> Result<(), crate::WindowError> {
        if !place.is_finite() {
            return Err(crate::WindowError::NotFinite);
        }
        self.place = place.clamp(0.0, 1.0);
        Ok(())
    }

    /// Whether follow is on: it moves the window only while playing (or to a host's follow time) and not detached.
    pub fn is_following(&self) -> bool {
        self.follow_on
    }

    /// Turns follow on, taking the view again, or off.
    pub fn set_following(&mut self, on: bool) {
        self.follow_on = on;
        self.detached = false;
        self.hosted = false;
    }

    /// Whether a pan or scrub by the person let go of follow until play starts again or [Self::set_following]
    /// takes the view back (IX-14: the view never resumes moving on its own).
    pub fn is_detached(&self) -> bool {
        self.detached
    }

    /// Whether follow moves the window to a host's follow time now: on and not let go, playing or not.
    pub(crate) fn holds(&self) -> bool {
        self.follow_on && !self.detached
    }

    /// Whether follow moves the window now.
    pub(crate) fn steers(&self) -> bool {
        self.follow_on && !self.detached && self.playing.is_some()
    }

    /// Whether follow moves the window, playing or to a host's follow time.
    pub(crate) fn moves(&self) -> bool {
        self.steers() || (self.holds() && self.hosted)
    }

    /// A pan or scrub by the person: follow, while on, lets go of the window. A zoom keeps follow.
    pub(crate) fn let_go(&mut self) {
        if self.follow_on {
            self.detached = true;
        }
        self.hosted = false;
    }
}
