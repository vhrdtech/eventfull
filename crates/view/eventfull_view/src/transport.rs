//! The replay transport (IX-15, IX-21, IX-22, TL-212): play, pause, the J / K / L speed steps and those below real time
//! (TL-397), loop play of the selection, follow, and where the playhead's time comes from.
//!
//! The playhead is the view's cursor. With [PlaySource::Own] the view moves it by a [PlayClock]'s time times the
//! speed ([ViewState::advance](crate::ViewState::advance)); with [PlaySource::Host] the host's player owns time (the
//! app's audio position) and puts the playhead each frame ([ViewState::drive](crate::ViewState::drive)), reading the
//! transport to know whether to play and how fast. Either way, follow keeps the playhead in view while playing; a
//! host's own follow time, such as the newest tick of live data, it keeps in view playing or not
//! ([ViewState::follow_to](crate::ViewState::follow_to)).
//!
//! Loop play (TL-212) plays the selection's range again and again until paused
//! ([ViewState::play_loop](crate::ViewState::play_loop)). The range is the selection's at each frame, so a selection
//! changed while looping loops the new one. On the own clock the view wraps the playhead; a host's player reads
//! [ViewState::loop_span](crate::ViewState::loop_span) and seeks where [ViewState::loop_seek](crate::ViewState::loop_seek)
//! says.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use web_time::Instant;

use eventfull_store::Missed;
use eventfull_time::FloatSecs;
use shrink_wrap::prelude::*;

use crate::moments::Exact;
use crate::running::Course;
use crate::speed::{SPEED_LIMIT, Speed};

/// The top speed a transport starts with, in times real time: J and L step up to it each way.
pub const SPEED_TOP_DEFAULT: u8 = 8;

/// Where a page turn of [Follow::Page] puts the playhead: this fraction of the window in from the edge it enters by.
pub const FOLLOW_PAGE_LEAD: f64 = 0.05;

/// Where [Follow::Place] holds the followed time until the host or the person moves it: the window's middle.
pub const FOLLOW_PLACE_DEFAULT: f64 = 0.5;

/// A top speed a transport cannot take: 0, or past [SPEED_LIMIT].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TopSpeedError(pub u8);

impl core::fmt::Display for TopSpeedError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "a top speed of {} times real time is outside 1 to {SPEED_LIMIT}", self.0)
    }
}

impl std::error::Error for TopSpeedError {}

/// Where the playhead's time comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlaySource {
    /// The view moves the playhead by a [PlayClock]'s seconds times the speed: replay of a capture.
    #[default]
    Own,
    /// The host's player owns time and puts the playhead each frame; the transport says what it was asked to do.
    Host,
}

/// What a transport's source of time does at a speed that is no whole number of times real time, so at each one below real
/// time (TL-397).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlowPlay {
    /// It plays at any speed, as the view's own clock does.
    Plays,
    /// It plays at any speed, but without its sound: the transport's speed key says so.
    Silent,
    /// It plays at whole speeds alone: another is refused, and the transport's speed key says so.
    Refused,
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
    /// The window ends at the playhead and the view draws it as a sweep (TL-197, [crate::Sweep]): the data stands
    /// still and the playhead runs along, wrapping to the start edge.
    Sweep,
}

/// How follow moves the view (TL-197), a person's choice in the timeline's settings, saved in the layout
/// ([crate::Layout::follow]). Values may join; a build reads one it does not know as [FollowStyle::Scroll]
/// ([FollowStyle::known]).
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default), ww_repr = u4)]
pub enum FollowStyle {
    /// The followed time stays at follow's place and the data scrolls under it ([Follow::Place]). A series lane leaves
    /// its dots out while a followed frame moves its samples, by pan or zoom, more than half their spacing
    /// ([SeriesLane::hide_moving_dots](crate::series::SeriesLane::hide_moving_dots)): dots that move most of their
    /// spacing in a frame seem to crawl back (the wagon-wheel effect). The line stays; the dots come back once the
    /// view stops or is let go.
    #[default]
    Scroll,
    /// The window turns a page when the followed time reaches its far edge ([Follow::Page]).
    Page,
    /// The data stands still and the followed time runs along the window, wrapping to its start edge over the page
    /// before behind a gap, as a patient monitor draws ([Follow::Sweep], [crate::Sweep]). The window always shows the
    /// newest span. Idle time is not folded while it sweeps: folds would move the data.
    Sweep,
}

impl FollowStyle {
    /// The style itself, or the default for one a newer layout saved that this build does not know.
    pub fn known(self) -> Self {
        match self {
            Self::Unknown(_) => Self::Scroll,
            s => s,
        }
    }

    /// How the transport follows in this style.
    pub fn follow(self) -> Follow {
        match self.known() {
            Self::Page => Follow::Page,
            Self::Sweep => Follow::Sweep,
            _ => Follow::Place,
        }
    }

    /// Whether a series lane leaves its dots out while a followed view moves them fast: while the data scrolls.
    pub fn hides_fast_dots(self) -> bool {
        self.known() == Self::Scroll
    }
}

/// Time that only goes forward, as the transport's own clock reads it.
pub trait PlayClock: core::fmt::Debug + Send + Sync {
    /// The time since some fixed instant; never less than an earlier reading.
    fn now(&self) -> FloatSecs;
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
    fn now(&self) -> FloatSecs {
        FloatSecs::of(self.since.elapsed().as_secs_f64())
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

    /// Moves the clock on by `d`; a step that is not finite or not above zero changes nothing.
    pub fn step(&self, d: FloatSecs) {
        let d = d.get();
        if d.is_finite() && d > 0.0 {
            let add = |bits: u64| Some((f64::from_bits(bits) + d).to_bits());
            // `add` always answers, so the update cannot fail
            let _was = self.bits.try_update(Ordering::AcqRel, Ordering::Acquire, add);
        }
    }
}

impl PlayClock for ManualPlayClock {
    fn now(&self) -> FloatSecs {
        FloatSecs::of(f64::from_bits(self.bits.load(Ordering::Acquire)))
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
#[derive(Debug, Clone, Copy)]
pub struct Transport {
    source: PlaySource,
    playing: Option<Speed>,
    /// The fastest J and L step to, either way: 1 to [SPEED_LIMIT].
    top: i8,
    follow: Follow,
    /// Where [Follow::Place] holds the followed time: a fraction of the window from its start edge, 0 to 1.
    place: f64,
    follow_on: bool,
    detached: bool,
    /// Whether play loops the selection's range (TL-212); only while playing.
    looping: bool,
    /// Whether a host's follow time ([ViewState::follow_to](crate::ViewState::follow_to)) moved the window since
    /// follow last took it.
    pub(crate) hosted: bool,
    /// The play under way from where it last started or changed; none until the next advance takes it, and while the
    /// host puts the playhead without a clock.
    pub(crate) course: Option<Course>,
    /// While playing: where the playhead stood when play began or the person last put the cursor; none until the next
    /// playhead move takes it, and while paused.
    pub(crate) from: Option<Exact>,
    /// Where the last play began, kept over a pause: where Stop puts the playhead back (TL-237). None before any
    /// play, and once the person puts the cursor while paused.
    pub(crate) started: Option<Exact>,
    /// Whether play stops at the end of a recorded stretch (TL-359); only while playing.
    stretch: bool,
    /// The end it stops at; none until the next playhead move finds it, and while play goes on.
    pub(crate) until: Option<eventfull_time::Tick>,
    /// What the host's player waits for (TL-379).
    waiting: Option<Missed>,
    /// What the host's player does below real time (TL-397).
    slow: SlowPlay,
}

impl PartialEq for Transport {
    fn eq(&self, o: &Self) -> bool {
        let Self {
            source,
            playing,
            top,
            follow,
            place,
            follow_on,
            detached,
            looping,
            hosted,
            course,
            from,
            started,
            stretch,
            until,
            waiting,
            slow,
        } = *self;
        (
            source,
            playing,
            top,
            follow,
            place,
            follow_on,
            detached,
            looping,
            hosted,
            from,
            started,
            (stretch, until, waiting, slow),
        ) == (
            o.source,
            o.playing,
            o.top,
            o.follow,
            o.place,
            o.follow_on,
            o.detached,
            o.looping,
            o.hosted,
            o.from,
            o.started,
            (o.stretch, o.until, o.waiting, o.slow),
        ) && course == o.course
    }
}

impl Transport {
    /// Paused, on the view's own clock, following at the window's middle, its top speed [SPEED_TOP_DEFAULT].
    pub fn new() -> Self {
        Self {
            source: PlaySource::Own,
            playing: None,
            top: SPEED_TOP_DEFAULT.cast_signed(),
            follow: Follow::Place,
            place: FOLLOW_PLACE_DEFAULT,
            follow_on: true,
            detached: false,
            looping: false,
            hosted: false,
            course: None,
            from: None,
            started: None,
            stretch: false,
            until: None,
            waiting: None,
            slow: SlowPlay::Refused,
        }
    }

    /// Where the playhead's time comes from.
    pub fn source(&self) -> PlaySource {
        self.source
    }

    /// Sets where the playhead's time comes from; playing goes on from where the playhead is. It pauses where the new
    /// source refuses the speed ([Self::slow_play]).
    pub fn set_source(&mut self, source: PlaySource) {
        self.source = source;
        self.course = None;
        self.hold_to_slow_play();
    }

    /// What the source of time does at a speed that is no whole number of times real time (TL-397). The view's own clock
    /// plays at any speed.
    pub fn slow_play(&self) -> SlowPlay {
        match self.source {
            PlaySource::Own => SlowPlay::Plays,
            PlaySource::Host => self.slow,
        }
    }

    /// Says what the host's player does below real time (TL-397). Until then it is taken to refuse that, so a player that
    /// knows whole speeds alone is never asked for another. Play the player refuses pauses.
    pub fn set_slow_play(&mut self, slow: SlowPlay) {
        self.slow = slow;
        self.hold_to_slow_play();
    }

    /// Whether the source of time plays at `speed` ([Self::slow_play]).
    pub fn takes(&self, speed: Speed) -> bool {
        speed.whole().is_some() || self.slow_play() != SlowPlay::Refused
    }

    /// Pauses play at a speed the source of time refuses.
    fn hold_to_slow_play(&mut self) {
        if self.playing.is_some_and(|s| !self.takes(s)) {
            self.pause();
        }
    }

    /// The speed while playing; none while paused.
    pub fn playing(&self) -> Option<Speed> {
        self.playing
    }

    /// Plays at `speed` from where the playhead is; follow takes the view again. A play to a stretch's end stays one.
    /// A speed the source of time refuses ([Self::takes]) changes nothing.
    pub fn play(&mut self, speed: Speed) {
        if !self.takes(speed) {
            return;
        }
        self.playing = Some(speed);
        self.until = None;
        self.course = None;
        self.detached = false;
    }

    /// Pauses (K); a loop play stops too. Where play began stays for Stop
    /// ([ViewState::stop](crate::ViewState::stop)).
    pub fn pause(&mut self) {
        self.playing = None;
        self.looping = false;
        self.course = None;
        self.from = None;
        self.stretch = false;
        self.until = None;
    }

    /// What the host's player waits for (TL-379): bytes of another PC on their way, or that PC itself. None while it has
    /// what it needs, and on the view's own clock.
    pub fn waiting(&self) -> Option<Missed> {
        self.waiting.filter(|_| self.source == PlaySource::Host)
    }

    /// Says what the host's player waits for, none for nothing. A player that drives the view says it at each drive.
    pub fn set_waiting(&mut self, waiting: Option<Missed>) {
        self.waiting = waiting;
    }

    /// Whether play loops the selection's range (TL-212): set by
    /// [ViewState::play_loop](crate::ViewState::play_loop), ended by a pause or a selection without a range. A speed
    /// step keeps it.
    pub fn is_looping(&self) -> bool {
        self.looping
    }

    /// Loops while playing, or stops looping, play going on.
    pub(crate) fn set_looping(&mut self, on: bool) {
        self.looping = on && self.playing.is_some();
        if self.looping {
            self.stretch = false;
            self.until = None;
        }
    }

    /// Whether play stops at the end of a recorded stretch (TL-359): set by
    /// [ViewState::play_stretch](crate::ViewState::play_stretch), ended by a pause or a loop. A speed step keeps it.
    pub fn plays_stretch(&self) -> bool {
        self.stretch
    }

    /// Whether play goes on over the gaps to the end of the run, neither stopping at a stretch's end nor looping (TL-359).
    pub fn plays_through(&self) -> bool {
        self.playing.is_some() && !self.stretch && !self.looping
    }

    /// Plays on over the gaps to the end of the run (TL-359): paused, forward in real time; a play to a stretch's end or a
    /// loop goes on without a stop, at its speed.
    pub fn play_through(&mut self) {
        if self.playing.is_none() {
            self.play(Speed::FORWARD);
        }
        self.stretch = false;
        self.until = None;
        self.looping = false;
    }

    /// Stops at the end of a stretch from now on while playing, no longer looping.
    pub(crate) fn set_stretch(&mut self) {
        self.stretch = self.playing.is_some();
        self.until = None;
        self.looping = false;
    }

    /// Pauses while playing, else plays forward in real time, on over the gaps.
    pub fn play_pause(&mut self) {
        match self.playing {
            Some(_) => self.pause(),
            None => self.play(Speed::FORWARD),
        }
    }

    /// One step toward forward (L): paused, forward in real time; forward, one times faster up to the top speed;
    /// backward, one times slower, and from backward in real time to forward in real time. Below real time (TL-397)
    /// forward goes one rung faster, and backward turns to forward at the same speed.
    pub fn forward(&mut self) {
        self.play(Speed::toward(self.playing, false, self.top));
    }

    /// One step toward backward (J): paused, backward in real time; forward, one times slower, and from forward in
    /// real time to backward in real time; backward, one times faster up to the top speed. Below real time (TL-397) as
    /// [Self::forward], the other way.
    pub fn reverse(&mut self) {
        self.play(Speed::toward(self.playing, true, self.top));
    }

    /// One step slower the same way (Shift+J, TL-397): one times slower down to real time, then down the ladder of
    /// [Speed::slower] to 1 ns of data per second. Paused, forward at the first rung below real time. False, changing
    /// nothing, where there is no slower speed or the source of time refuses it ([Self::takes]).
    pub fn slower(&mut self) -> bool {
        let Some(next) = self.next_slower() else { return false };
        self.play(next);
        true
    }

    /// The speed [Self::slower] plays at; none where it does nothing.
    pub fn next_slower(&self) -> Option<Speed> {
        self.playing.unwrap_or(Speed::FORWARD).slower().filter(|&s| self.takes(s))
    }

    /// The fastest J and L step to, either way, in times real time.
    pub fn top_speed(&self) -> u8 {
        self.top.unsigned_abs()
    }

    /// Sets the fastest J and L step to; play faster than it goes on at it, the same way.
    ///
    /// # Errors
    ///
    /// A top of 0 or past [SPEED_LIMIT]; the top stays.
    pub fn set_top_speed(&mut self, top: u8) -> Result<(), TopSpeedError> {
        let t = i8::try_from(top).ok().filter(|&t| t > 0).ok_or(TopSpeedError(top))?;
        self.top = t;
        if let Some(s) = self.playing
            && s.at_most(t) != s
        {
            self.play(s.at_most(t));
        }
        Ok(())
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

    /// Turns follow on, taking the view again, or off; [ViewState::set_following](crate::ViewState::set_following)
    /// also shows the playhead at once.
    pub(crate) fn set_following(&mut self, on: bool) {
        self.follow_on = on;
        self.detached = false;
        self.hosted = false;
    }

    /// Whether a pan or scrub by the person let go of follow until play starts again or
    /// [ViewState::set_following](crate::ViewState::set_following) takes the view back (IX-14: the view never resumes
    /// moving on its own).
    pub fn is_detached(&self) -> bool {
        self.detached
    }

    /// Whether follow holds the view: on and not let go, so it moves the window to a host's follow time now, playing
    /// or not; a follow button shows it on.
    pub fn holds(&self) -> bool {
        self.follow_on && !self.detached
    }

    /// Whether follow moves the window now.
    pub(crate) fn steers(&self) -> bool {
        self.follow_on && !self.detached && self.playing.is_some()
    }

    /// Whether follow moves the window, playing or to a host's follow time.
    pub fn moves(&self) -> bool {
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
