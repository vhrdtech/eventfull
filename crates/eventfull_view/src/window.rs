//! The visible window: f64 seconds from an [AxisAnchor] on the reference clock, and its conversion to pixels.

use core::fmt;

use eventfull_time::{AxisAnchor, Clock, ClockKey, Rounding, Tick, TickSpan};

/// The shortest visible span of the default settings, in seconds.
pub const SPAN_MIN_S_DEFAULT: f64 = 1e-12;
/// How much one zoom step of the default settings scales the span.
pub const ZOOM_STEP_DEFAULT: f64 = 2.0;
/// The room a fit of the default settings leaves on each side, as a fraction of the range.
pub const FIT_MARGIN_DEFAULT: f64 = 0.05;
/// The largest fit margin: half the range on each side would leave no room for the range itself.
pub const FIT_MARGIN_MAX: f64 = 0.5;
/// How long a stretch where no track has data lasts at least, in seconds, before the default settings fold it (TL-50).
pub const IDLE_MIN_S_DEFAULT: f64 = 0.5;

/// Limits and steps of navigation, checked when made: [ViewSettings::default] or [ViewSettings::new].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewSettings {
    span_min_s: f64,
    span_max_s: Option<f64>,
    zoom_step: f64,
    fit_margin: f64,
    idle_min_s: f64,
}

/// Why settings were refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsError {
    /// A value that is not finite.
    NotFinite,
    /// A shortest span that is not above zero.
    SpanMin,
    /// A longest span below the shortest.
    SpanOrder,
    /// A zoom step that is not above 1.
    ZoomStep,
    /// A fit margin below zero or from [FIT_MARGIN_MAX] up.
    FitMargin,
    /// A shortest idle stretch below zero.
    IdleMin,
}

impl fmt::Display for SettingsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFinite => write!(f, "a view setting is not finite"),
            Self::SpanMin => write!(f, "the shortest span is not above zero"),
            Self::SpanOrder => write!(f, "the longest span is below the shortest"),
            Self::ZoomStep => write!(f, "the zoom step is not above 1"),
            Self::FitMargin => write!(f, "the fit margin is outside 0 to {FIT_MARGIN_MAX}"),
            Self::IdleMin => write!(f, "the shortest idle stretch to fold is below zero"),
        }
    }
}

impl core::error::Error for SettingsError {}

impl ViewSettings {
    /// Spans from `span_min_s` to `span_max_s` seconds, a zoom step of `zoom_step` and a fit margin of `fit_margin`.
    /// No longest span leaves the reference clock's whole `i64` range as the limit. Idle stretches fold from
    /// [IDLE_MIN_S_DEFAULT] up; [Self::with_idle_min_s] sets another length.
    pub fn new(span_min_s: f64, span_max_s: Option<f64>, zoom_step: f64, fit_margin: f64) -> Result<Self, SettingsError> {
        let max = span_max_s.unwrap_or(f64::MAX);
        if ![span_min_s, max, zoom_step, fit_margin].iter().all(|v| v.is_finite()) {
            return Err(SettingsError::NotFinite);
        }
        if span_min_s <= 0.0 {
            return Err(SettingsError::SpanMin);
        }
        if max < span_min_s {
            return Err(SettingsError::SpanOrder);
        }
        if zoom_step <= 1.0 {
            return Err(SettingsError::ZoomStep);
        }
        if !(0.0..FIT_MARGIN_MAX).contains(&fit_margin) {
            return Err(SettingsError::FitMargin);
        }
        Ok(Self {
            span_min_s,
            span_max_s,
            zoom_step,
            fit_margin,
            idle_min_s: IDLE_MIN_S_DEFAULT,
        })
    }

    /// These settings with idle stretches folded from `idle_min_s` seconds up (TL-50): a stretch where no track has
    /// data and shorter than that keeps true time. Refused below zero or not finite.
    pub fn with_idle_min_s(self, idle_min_s: f64) -> Result<Self, SettingsError> {
        if !idle_min_s.is_finite() {
            return Err(SettingsError::NotFinite);
        }
        if idle_min_s < 0.0 {
            return Err(SettingsError::IdleMin);
        }
        Ok(Self { idle_min_s, ..self })
    }

    /// The shortest visible span, in seconds.
    pub fn span_min_s(&self) -> f64 {
        self.span_min_s
    }

    /// The longest visible span, in seconds; none is the reference clock's whole `i64` range.
    pub fn span_max_s(&self) -> Option<f64> {
        self.span_max_s
    }

    /// How much one zoom step scales the span, above 1.
    pub fn zoom_step(&self) -> f64 {
        self.zoom_step
    }

    /// Room left on each side when a view fits a range, as a fraction of the range.
    pub fn fit_margin(&self) -> f64 {
        self.fit_margin
    }

    /// How long a stretch where no track has data lasts at least, in seconds, to fold (TL-50).
    pub fn idle_min_s(&self) -> f64 {
        self.idle_min_s
    }
}

impl Default for ViewSettings {
    fn default() -> Self {
        Self {
            span_min_s: SPAN_MIN_S_DEFAULT,
            span_max_s: None,
            zoom_step: ZOOM_STEP_DEFAULT,
            fit_margin: FIT_MARGIN_DEFAULT,
            idle_min_s: IDLE_MIN_S_DEFAULT,
        }
    }
}

/// The length along the time axis a view draws its window in, in points: finite and above zero. The axis may run
/// across or down; the view model never names a direction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Viewport {
    len_px: f64,
}

impl Viewport {
    /// A viewport `len_px` long; `None` unless finite and above zero.
    pub fn new(len_px: f64) -> Option<Self> {
        (len_px.is_finite() && len_px > 0.0).then_some(Self { len_px })
    }

    /// The length along the time axis in points.
    pub fn len_px(&self) -> f64 {
        self.len_px
    }
}

/// Why a window or a move of it was refused.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WindowError {
    /// A value that is not finite: NaN or infinite.
    NotFinite,
    /// A span or a zoom factor that is not above zero.
    NotPositive,
    /// A window or tick on another clock than the view's reference clock.
    ClockMismatch {
        /// The view's reference clock.
        expected: ClockKey,
        /// The clock given.
        got: ClockKey,
    },
    /// A tick past what `i64` holds.
    Overflow,
    /// A span too short for f64 to tell the window's end from its start, so far from the anchor.
    Unresolved,
    /// A shortest span of the settings above the reference clock's whole `i64` range.
    SpanMinPastClock,
    /// A saved window without the reference clock it counts.
    NoReference,
    /// A span outside what the view shows: its settings' limits or the reference clock's range.
    SpanOutside,
}

impl fmt::Display for WindowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFinite => write!(f, "a window value is not finite"),
            Self::NotPositive => write!(f, "a span or zoom factor is not above zero"),
            Self::ClockMismatch { expected, got } => write!(f, "clock {} where the view counts clock {}", got.0, expected.0),
            Self::Overflow => write!(f, "a tick past i64"),
            Self::Unresolved => write!(f, "a span too short to tell its end from its start this far from the anchor"),
            Self::SpanMinPastClock => write!(f, "the shortest span is longer than the clock's whole range"),
            Self::NoReference => write!(f, "a saved window without its reference clock"),
            Self::SpanOutside => write!(f, "a span outside the view's limits"),
        }
    }
}

impl core::error::Error for WindowError {}

/// The visible window: `start_s` to `start_s + span_s` seconds from an anchor tick of the reference clock.
///
/// The anchor keeps f64 offsets precise: [Window::rebased] moves it to the window when it falls more than
/// [ANCHOR_DISTANCE_SPANS_MAX](eventfull_time::ANCHOR_DISTANCE_SPANS_MAX) spans away.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Window {
    anchor: AxisAnchor,
    start_s: f64,
    span_s: f64,
}

impl Window {
    /// The window from `start_s` for `span_s` seconds after `anchor`.
    pub fn new(anchor: AxisAnchor, start_s: f64, span_s: f64) -> Result<Self, WindowError> {
        if !start_s.is_finite() || !span_s.is_finite() || !(start_s + span_s).is_finite() {
            return Err(WindowError::NotFinite);
        }
        if span_s <= 0.0 {
            return Err(WindowError::NotPositive);
        }
        if start_s + span_s <= start_s {
            return Err(WindowError::Unresolved);
        }
        Ok(Self { anchor, start_s, span_s })
    }

    /// The window showing exactly `span` of `clock`, anchored at its start; an instant is refused.
    pub fn of_ticks(clock: &Clock, span: TickSpan) -> Result<Self, WindowError> {
        let anchor = AxisAnchor::new(clock.key(), span.start());
        let end = anchor.seconds(clock, span.end()).ok_or(WindowError::Overflow)?;
        Self::new(anchor, 0.0, end)
    }

    /// The anchor offsets count from.
    pub fn anchor(&self) -> AxisAnchor {
        self.anchor
    }

    /// The reference clock.
    pub fn clock(&self) -> ClockKey {
        self.anchor.clock
    }

    /// Seconds from the anchor to the start edge, where time is earliest.
    pub fn start_s(&self) -> f64 {
        self.start_s
    }

    /// The visible span in seconds.
    pub fn span_s(&self) -> f64 {
        self.span_s
    }

    /// Seconds from the anchor to the end edge, where time is latest.
    pub fn end_s(&self) -> f64 {
        self.start_s + self.span_s
    }

    /// Seconds from the anchor to the middle.
    pub fn center_s(&self) -> f64 {
        self.start_s + self.span_s / 2.0
    }

    /// Seconds from the anchor at `along_px` points along the axis from the start edge.
    pub fn seconds_at_px(&self, along_px: f64, vp: Viewport) -> f64 {
        self.start_s + along_px / vp.len_px * self.span_s
    }

    /// Points along the axis from the start edge at `s` seconds from the anchor.
    pub fn px_at_seconds(&self, s: f64, vp: Viewport) -> f64 {
        (s - self.start_s) / self.span_s * vp.len_px
    }

    /// Seconds from the anchor to `t` of `clock`.
    pub fn seconds_of(&self, clock: &Clock, t: Tick) -> Result<f64, WindowError> {
        self.check(clock)?;
        self.anchor.seconds(clock, t).ok_or(WindowError::Overflow)
    }

    /// The tick of `clock` at `s` seconds from the anchor, rounded by `r`.
    pub fn tick_at(&self, clock: &Clock, s: f64, r: Rounding) -> Result<Tick, WindowError> {
        self.check(clock)?;
        self.anchor.tick_at(clock, s, r).ok_or(WindowError::Overflow)
    }

    /// The ticks the window covers, rounded outward and cut to the clock's `i64` range.
    pub fn visible(&self, clock: &Clock) -> Result<TickSpan, WindowError> {
        let start = self.tick_at_saturating(clock, self.start_s, Rounding::Floor)?;
        let end = self.tick_at_saturating(clock, self.end_s(), Rounding::Ceil)?;
        TickSpan::new(start, end).ok_or(WindowError::NotPositive)
    }

    /// The tick at `s` seconds from the anchor, or the clock's first or last tick when `s` lies past them.
    fn tick_at_saturating(&self, clock: &Clock, s: f64, r: Rounding) -> Result<Tick, WindowError> {
        match self.tick_at(clock, s, r) {
            Err(WindowError::Overflow) if s < 0.0 => Ok(Tick(i64::MIN)),
            Err(WindowError::Overflow) => Ok(Tick(i64::MAX)),
            other => other,
        }
    }

    /// The same window with the anchor moved to its start when it sits too far away for f64 offsets.
    pub fn rebased(&self, clock: &Clock) -> Result<Self, WindowError> {
        let anchor = self.anchor.rebased(self.visible(clock)?);
        if anchor == self.anchor {
            return Ok(*self);
        }
        let moved = self.anchor.seconds(clock, anchor.tick).ok_or(WindowError::Overflow)?;
        Self::new(anchor, self.start_s - moved, self.span_s)
    }

    /// The window moved by `ds` seconds.
    pub fn panned(&self, ds: f64) -> Result<Self, WindowError> {
        Self::new(self.anchor, self.start_s + ds, self.span_s)
    }

    /// The window scaled by `1 / factor` about `about_s`, which stays where it is on screen.
    pub fn zoomed(&self, about_s: f64, factor: f64) -> Result<Self, WindowError> {
        if !factor.is_finite() || !about_s.is_finite() {
            return Err(WindowError::NotFinite);
        }
        if factor <= 0.0 {
            return Err(WindowError::NotPositive);
        }
        Self::new(self.anchor, about_s - (about_s - self.start_s) / factor, self.span_s / factor)
    }

    /// The window with `span_s` about the same middle.
    pub fn with_span(&self, span_s: f64) -> Result<Self, WindowError> {
        Self::new(self.anchor, self.center_s() - span_s / 2.0, span_s)
    }

    /// The window moved, keeping its span, so it lies between `first_s` and `last_s` seconds from the anchor: when
    /// it is longer, it starts at `first_s`.
    pub(crate) fn kept_within(&self, first_s: f64, last_s: f64) -> Result<Self, WindowError> {
        let start = self.start_s.min(last_s - self.span_s).max(first_s);
        if start == self.start_s {
            return Ok(*self);
        }
        Self::new(self.anchor, start, self.span_s)
    }

    /// The window centred on `center_s` with the same span.
    pub fn centred(&self, center_s: f64) -> Result<Self, WindowError> {
        Self::new(self.anchor, center_s - self.span_s / 2.0, self.span_s)
    }

    /// The window with its span held inside the settings' limits, about its middle.
    pub(crate) fn limited(&self, span_min_s: f64, span_max_s: f64) -> Result<Self, WindowError> {
        if span_min_s > span_max_s {
            return Err(WindowError::SpanMinPastClock);
        }
        let span = self.span_s.clamp(span_min_s, span_max_s);
        if span == self.span_s {
            return Ok(*self);
        }
        Self::new(self.anchor, self.center_s() - span / 2.0, span)
    }

    fn check(&self, clock: &Clock) -> Result<(), WindowError> {
        if clock.key() == self.anchor.clock {
            Ok(())
        } else {
            Err(WindowError::ClockMismatch { expected: self.anchor.clock, got: clock.key() })
        }
    }
}
